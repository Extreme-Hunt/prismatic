//! `xtask bundle`: installers for the release `prismatic` binary, built with
//! the same `tauri-bundler` as 1.0.0 so they upgrade it in place.
//!
//! Identity that must never change (it is what Windows Installer, NSIS,
//! dpkg and rpm use to recognise an upgrade of 1.0.0):
//! - product name `Prismatic`, identifier `com.extremehunt.prismatic`,
//!   binary `prismatic`, publisher/manufacturer `extremehunt`;
//! - MSI UpgradeCode `{53D511D8-45B5-5BBA-B5C7-C1399E477853}` (pinned below,
//!   and equal to the bundler's default for `Prismatic`);
//! - NSIS `installMode: both` (per-user `%LOCALAPPDATA%\Programs\Prismatic`,
//!   per-machine `C:\Program Files\Prismatic`);
//! - deb/rpm package name `prismatic`.
//!
//! The bundler patches the install-type marker (`__TAURI_BUNDLE_TYPE_VAR_UNK`,
//! see `crates/prismatic/src/bundle.rs`) in the binary for each package, so
//! the 2.x updater knows how it was installed.

use anyhow::{bail, Context, Result};
use std::path::{Path, PathBuf};
use tauri_bundler::bundle::{
    AppCategory, BundleBinary, BundleSettings, DebianSettings, NsisSettings, PackageSettings,
    PackageType, RpmSettings, SettingsBuilder, WindowsSettings, WixSettings,
};
use tauri_utils::config::{NSISInstallerMode, WebviewInstallMode};

pub const PRODUCT_NAME: &str = "Prismatic";
pub const IDENTIFIER: &str = "com.extremehunt.prismatic";
pub const PUBLISHER: &str = "extremehunt";
pub const BINARY: &str = "prismatic";
/// Read from the real 1.0.0 MSI; must match or the MSI installs side by side.
pub const UPGRADE_CODE: &str = "53D511D8-45B5-5BBA-B5C7-C1399E477853";

/// The marker the bundler looks for; must be in the binary before bundling.
const MARKER: &[u8] = b"__TAURI_BUNDLE_TYPE_VAR_UNK";

pub struct Args {
    pub targets: Vec<String>,
    /// Folder holding the release `prismatic` binary (default: target/release).
    pub binary_dir: Option<PathBuf>,
    /// Copy the installers here (flat), in addition to target/release/bundle.
    pub out_dir: Option<PathBuf>,
}

pub fn command(args: &Args) -> Result<()> {
    let root = workspace_root();
    let package_types = parse_targets(&args.targets)?;
    let binary_dir = match &args.binary_dir {
        Some(dir) => dir.clone(),
        None => target_dir(&root).join("release"),
    };
    let binary_dir = std::path::absolute(&binary_dir)?;
    let binary = binary_dir.join(format!("{BINARY}{}", std::env::consts::EXE_SUFFIX));
    check_marker(&binary)?;

    let manifest = read_manifest(&root.join("crates/prismatic/Cargo.toml"))?;
    let settings = SettingsBuilder::new()
        .project_out_directory(&binary_dir)
        .package_types(package_types.clone())
        .package_settings(PackageSettings {
            product_name: PRODUCT_NAME.into(),
            version: manifest.version.clone(),
            description: manifest.description.clone(),
            homepage: Some("https://github.com/Extreme-Hunt/prismatic".into()),
            authors: None,
            default_run: Some(BINARY.into()),
        })
        .bundle_settings(bundle_settings(&root.join("packaging"), &manifest)?)
        .binaries(vec![BundleBinary::new(BINARY.into(), true)])
        // Debug makes the bundler log the output of WiX, NSIS and linuxdeploy.
        .log_level(log::max_level().to_level().unwrap_or(log::Level::Info))
        .build()
        .context("invalid bundler settings")?;

    let bundles = tauri_bundler::bundle_project(&settings).context("bundling failed")?;
    let paths: Vec<PathBuf> = bundles.into_iter().flat_map(|b| b.bundle_paths).collect();
    if paths.is_empty() {
        bail!("the bundler produced nothing for {:?}", args.targets);
    }
    if let Some(out) = &args.out_dir {
        std::fs::create_dir_all(out)?;
        for path in &paths {
            let name = path.file_name().context("bundle without a file name")?;
            std::fs::copy(path, out.join(name))
                .with_context(|| format!("couldn't copy {}", path.display()))?;
        }
    }
    for path in &paths {
        let size = std::fs::metadata(path).map(|m| m.len()).unwrap_or(0);
        println!("bundle: {} ({:.1} MB)", path.display(), size as f64 / 1e6);
    }
    Ok(())
}

/// `--target` values to bundler package types. `all-for-host` is MSI + NSIS
/// on Windows and deb + rpm + AppImage on Linux.
pub fn parse_targets(targets: &[String]) -> Result<Vec<PackageType>> {
    let mut types = Vec::new();
    for target in targets.iter().flat_map(|t| t.split(',')) {
        let more: &[PackageType] = match target.trim() {
            "msi" => &[PackageType::WindowsMsi],
            "nsis" => &[PackageType::Nsis],
            "deb" => &[PackageType::Deb],
            "rpm" => &[PackageType::Rpm],
            "appimage" => &[PackageType::AppImage],
            "all-for-host" if cfg!(windows) => &[PackageType::WindowsMsi, PackageType::Nsis],
            "all-for-host" if cfg!(target_os = "linux") => {
                &[PackageType::Deb, PackageType::Rpm, PackageType::AppImage]
            }
            "all-for-host" => bail!("no installers are defined for this OS"),
            other => bail!(
                "unknown bundle target `{other}` (msi, nsis, deb, rpm, appimage, all-for-host)"
            ),
        };
        for t in more {
            if !types.contains(t) {
                types.push(*t);
            }
        }
    }
    if types.is_empty() {
        bail!("usage: xtask bundle --target <msi|nsis|deb|rpm|appimage|all-for-host>");
    }
    Ok(types)
}

#[allow(deprecated)] // `WindowsSettings::icon_path` is still what the MSI uses.
fn bundle_settings(packaging: &Path, manifest: &Manifest) -> Result<BundleSettings> {
    let packaging = std::path::absolute(packaging)?;
    let file = |rel: &str| -> Result<PathBuf> {
        let path = packaging.join(rel);
        if !path.is_file() {
            bail!("missing packaging file {}", path.display());
        }
        Ok(path)
    };
    let icon_ico = file("icons/icon.ico")?;
    let icons = [
        "icons/32x32.png",
        "icons/128x128.png",
        "icons/128x128@2x.png",
        "icons/icon.ico",
    ]
    .iter()
    .map(|rel| file(rel).map(|p| p.display().to_string()))
    .collect::<Result<Vec<_>>>()?;

    Ok(BundleSettings {
        identifier: Some(IDENTIFIER.into()),
        publisher: Some(PUBLISHER.into()),
        homepage: Some("https://github.com/Extreme-Hunt/prismatic".into()),
        icon: Some(icons),
        license: Some(manifest.license.clone()),
        license_file: Some(file("license.rtf")?),
        category: Some(AppCategory::Utility),
        short_description: Some(manifest.description.clone()),
        deb: DebianSettings {
            depends: Some(linux_deb_depends()),
            recommends: Some(vec!["xdg-desktop-portal | zenity".into()]),
            section: Some("utils".into()),
            ..Default::default()
        },
        rpm: RpmSettings {
            depends: Some(linux_rpm_depends()),
            release: "1".into(),
            ..Default::default()
        },
        windows: WindowsSettings {
            icon_path: icon_ico.clone(),
            // A native app: no WebView2 step in either installer.
            webview_install_mode: WebviewInstallMode::Skip,
            wix: Some(WixSettings {
                version: msi_version(&manifest.version)?,
                upgrade_code: Some(UPGRADE_CODE.parse().context("bad UpgradeCode")?),
                banner_path: Some(file("wix/banner.bmp")?),
                dialog_image_path: Some(file("wix/dialog.bmp")?),
                ..Default::default()
            }),
            nsis: Some(NsisSettings {
                install_mode: NSISInstallerMode::Both,
                display_language_selector: false,
                header_image: Some(file("nsis/header.bmp")?),
                sidebar_image: Some(file("nsis/sidebar.bmp")?),
                installer_icon: Some(icon_ico),
                ..Default::default()
            }),
            ..Default::default()
        },
        ..Default::default()
    })
}

/// eframe with glow: libc, OpenGL/EGL, and X11 or Wayland (winit loads these
/// at run time). No WebKit or GTK.
fn linux_deb_depends() -> Vec<String> {
    [
        "libc6",
        "libgl1",
        "libegl1",
        "libxkbcommon0",
        "libxkbcommon-x11-0",
        "libx11-6",
        "libxcursor1",
        "libxrandr2",
        "libxi6",
        "libwayland-client0",
        "libwayland-egl1",
    ]
    .map(String::from)
    .to_vec()
}

fn linux_rpm_depends() -> Vec<String> {
    [
        "libGL.so.1()(64bit)",
        "libEGL.so.1()(64bit)",
        "libxkbcommon.so.0()(64bit)",
        "libxkbcommon-x11.so.0()(64bit)",
        "libX11.so.6()(64bit)",
        "libXcursor.so.1()(64bit)",
        "libXrandr.so.2()(64bit)",
        "libXi.so.6()(64bit)",
        "libwayland-client.so.0()(64bit)",
        "libwayland-egl.so.1()(64bit)",
    ]
    .map(String::from)
    .to_vec()
}

/// MSI ProductVersion must be numeric. A non-numeric pre-release (a dev
/// build such as `2.0.0-dev`) is packaged as its `major.minor.patch`; real
/// releases are plain versions and pass through unchanged.
pub fn msi_version(version: &str) -> Result<Option<String>> {
    let v = semver::Version::parse(version).with_context(|| format!("bad version {version}"))?;
    if v.pre.is_empty() || v.pre.as_str().parse::<u16>().is_ok() {
        return Ok(None);
    }
    log::warn!(
        "pre-release version {version}: the MSI is versioned {}.{}.{}",
        v.major,
        v.minor,
        v.patch
    );
    Ok(Some(format!("{}.{}.{}", v.major, v.minor, v.patch)))
}

/// The binary must carry the marker, or the bundler skips patching with only
/// a warning and the updater can't tell how the app was installed.
fn check_marker(binary: &Path) -> Result<()> {
    let data = std::fs::read(binary).with_context(|| {
        format!(
            "couldn't read {} (build it first: cargo build --release -p prismatic)",
            binary.display()
        )
    })?;
    if !data.windows(MARKER.len()).any(|w| w == MARKER) {
        bail!(
            "{} has no {} marker; was it already patched, or built without crates/prismatic/src/bundle.rs?",
            binary.display(),
            String::from_utf8_lossy(MARKER)
        );
    }
    Ok(())
}

pub struct Manifest {
    pub version: String,
    pub description: String,
    pub license: String,
}

pub fn read_manifest(path: &Path) -> Result<Manifest> {
    let text = std::fs::read_to_string(path)
        .with_context(|| format!("couldn't read {}", path.display()))?;
    let doc: toml::Table = text
        .parse()
        .with_context(|| format!("bad TOML in {}", path.display()))?;
    let package = doc
        .get("package")
        .and_then(|p| p.as_table())
        .context("no [package]")?;
    let get = |key: &str| package.get(key).and_then(|v| v.as_str()).map(String::from);
    Ok(Manifest {
        version: get("version").context("no package.version")?,
        description: get("description").unwrap_or_default(),
        // `license.workspace = true` in the crate; the workspace declares it.
        license: "GPL-3.0-only".into(),
    })
}

pub fn workspace_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("xtask lives in the workspace")
        .to_path_buf()
}

fn target_dir(root: &Path) -> PathBuf {
    std::env::var_os("CARGO_TARGET_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| root.join("target"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn upgrade_code_matches_1_0_0_and_the_bundler_default() {
        // tauri-bundler's default: uuid v5 (DNS namespace) of "<productName>.exe.app.x64".
        let derived = uuid::Uuid::new_v5(
            &uuid::Uuid::NAMESPACE_DNS,
            format!("{PRODUCT_NAME}.exe.app.x64").as_bytes(),
        );
        let expected = "{53D511D8-45B5-5BBA-B5C7-C1399E477853}";
        assert_eq!(
            format!("{{{}}}", derived.to_string().to_uppercase()),
            expected
        );
        let pinned: uuid::Uuid = UPGRADE_CODE.parse().unwrap();
        assert_eq!(pinned, derived);
    }

    #[test]
    fn identity_is_unchanged() {
        assert_eq!(PRODUCT_NAME, "Prismatic");
        assert_eq!(IDENTIFIER, "com.extremehunt.prismatic");
        assert_eq!(BINARY, "prismatic");
        // The MSI Manufacturer of 1.0.0 (the identifier's second part).
        assert_eq!(PUBLISHER, IDENTIFIER.split('.').nth(1).unwrap());
    }

    #[test]
    fn targets() {
        let t = |s: &str| parse_targets(&[s.to_string()]);
        assert_eq!(t("msi").unwrap(), [PackageType::WindowsMsi]);
        assert_eq!(t("deb,rpm").unwrap(), [PackageType::Deb, PackageType::Rpm]);
        assert_eq!(t("appimage").unwrap(), [PackageType::AppImage]);
        assert!(t("dmg").is_err());
        assert!(!t("all-for-host").unwrap().is_empty());
    }

    #[test]
    fn msi_versions() {
        assert_eq!(msi_version("2.0.0").unwrap(), None);
        assert_eq!(msi_version("2.0.0-dev").unwrap().as_deref(), Some("2.0.0"));
        assert_eq!(msi_version("2.0.0-3").unwrap(), None);
        assert!(msi_version("two").is_err());
    }

    #[test]
    fn packaging_files_exist() {
        let root = workspace_root();
        let manifest = read_manifest(&root.join("crates/prismatic/Cargo.toml")).unwrap();
        bundle_settings(&root.join("packaging"), &manifest).unwrap();
    }

    #[test]
    fn marker_check() {
        let dir = std::env::temp_dir().join(format!("xtask-marker-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let good = dir.join("good");
        std::fs::write(&good, b"..__TAURI_BUNDLE_TYPE_VAR_UNK..").unwrap();
        let patched = dir.join("patched");
        std::fs::write(&patched, b"..__TAURI_BUNDLE_TYPE_VAR_MSI..").unwrap();
        assert!(check_marker(&good).is_ok());
        assert!(check_marker(&patched).is_err());
        std::fs::remove_dir_all(&dir).ok();
    }
}
