//! `latest.json`, the update manifest read by the 1.0.0 updater
//! (tauri-plugin-updater 2.10.0) and by 2.x.
//!
//! Every platform entry points at a raw installer (no zip) and carries the
//! content of its `.sig` file. 1.0.0 looks up `{os}-x86_64-{installer}` and
//! then `{os}-x86_64`; 2.x also has `portable` for the standalone exe, and
//! the architectures `i686` and `aarch64`.
//!
//! There is no setup program since 2.0.0, so no `windows-x86_64-nsis` or
//! `windows-x86_64` entry: copies of 1.0.0 installed with it, and its
//! standalone exe, would run the MSI beside themselves. They find no update.

use anyhow::{bail, Context, Result};
use serde_json::{json, Map, Value};
use std::path::{Path, PathBuf};

/// latest.json keys and the end of the file name each points at, in the order
/// they are written. The portable zip, tar.gz, Flatpak and DMG have none: the
/// zip holds the standalone exe, and the others don't update themselves
/// (crates/prismatic/src/install.rs).
const KEYS: &[(&str, &str)] = &[
    ("windows-x86_64-msi", "-windows-x64.msi"),
    ("windows-x86_64-portable", "-windows-x64-standalone.exe"),
    ("windows-i686-msi", "-windows-x86.msi"),
    ("windows-i686-portable", "-windows-x86-standalone.exe"),
    ("windows-aarch64-msi", "-windows-arm64.msi"),
    ("windows-aarch64-portable", "-windows-arm64-standalone.exe"),
    ("linux-x86_64", "-linux-x86_64.AppImage"),
    ("linux-x86_64-appimage", "-linux-x86_64.AppImage"),
    ("linux-x86_64-deb", "-linux-x86_64.deb"),
    ("linux-x86_64-rpm", "-linux-x86_64.rpm"),
    ("linux-aarch64-appimage", "-linux-aarch64.AppImage"),
    ("linux-aarch64-deb", "-linux-aarch64.deb"),
    ("linux-aarch64-rpm", "-linux-aarch64.rpm"),
];

pub struct Args {
    pub version: String,
    pub notes_file: Option<PathBuf>,
    pub base_url: String,
    pub assets_dir: PathBuf,
    pub out: PathBuf,
}

pub fn command(args: &Args) -> Result<()> {
    let notes = match &args.notes_file {
        Some(path) => std::fs::read_to_string(path)
            .with_context(|| format!("couldn't read {}", path.display()))?,
        None => String::new(),
    };
    let names = list_files(&args.assets_dir)?;
    let mut sigs = Vec::new();
    for name in &names {
        let sig_path = args.assets_dir.join(format!("{name}.sig"));
        if let Ok(sig) = std::fs::read_to_string(&sig_path) {
            sigs.push((name.clone(), sig.trim().to_string()));
        }
    }
    let pub_date = chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true);
    let manifest = build(
        &args.version,
        notes.trim(),
        &pub_date,
        &args.base_url,
        &sigs,
    )?;
    let text = serde_json::to_string_pretty(&manifest)? + "\n";
    std::fs::write(&args.out, text)
        .with_context(|| format!("couldn't write {}", args.out.display()))?;
    println!("wrote {} with {} platforms", args.out.display(), KEYS.len());
    Ok(())
}

fn list_files(dir: &Path) -> Result<Vec<String>> {
    let mut names = Vec::new();
    for entry in
        std::fs::read_dir(dir).with_context(|| format!("couldn't list {}", dir.display()))?
    {
        let entry = entry?;
        if entry.file_type()?.is_file() {
            names.push(entry.file_name().to_string_lossy().into_owned());
        }
    }
    names.sort();
    Ok(names)
}

/// Build the manifest from `(asset file name, signature)` pairs. Every key
/// must find exactly one signed asset, so a missing installer or signature
/// fails the release instead of stranding a group of users.
pub fn build(
    version: &str,
    notes: &str,
    pub_date: &str,
    base_url: &str,
    signed_assets: &[(String, String)],
) -> Result<Value> {
    let version = version.trim_start_matches('v');
    if semver::Version::parse(version).is_err() {
        bail!("{version} is not a semantic version");
    }
    let base_url = base_url.trim_end_matches('/');
    let mut platforms = Map::new();
    for (key, ending) in KEYS {
        let found: Vec<&(String, String)> = signed_assets
            .iter()
            .filter(|(name, _)| name.ends_with(ending))
            .collect();
        let (name, signature) = match found.as_slice() {
            [one] => *one,
            [] => bail!("no signed asset for {key}; expected a file *{ending} and its .sig"),
            many => bail!(
                "several assets match {key}: {:?}",
                many.iter().map(|(n, _)| n).collect::<Vec<_>>()
            ),
        };
        platforms.insert(
            (*key).to_string(),
            json!({ "signature": signature, "url": format!("{base_url}/{}", encode(name)) }),
        );
    }
    Ok(json!({
        "version": version,
        "notes": notes,
        "pub_date": pub_date,
        "platforms": platforms,
    }))
}

/// Percent-encode what may not appear in a URL path segment.
fn encode(name: &str) -> String {
    let mut out = String::new();
    for b in name.bytes() {
        if b.is_ascii_alphanumeric() || b"-._~+".contains(&b) {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    // ---- A port of tauri-plugin-updater 2.10.0's manifest types and lookup
    // (src/updater.rs: RemoteRelease, ReleaseManifestPlatform, download_url).
    #[derive(Debug, serde::Deserialize)]
    struct ReleaseManifestPlatform {
        url: url::Url,
        signature: String,
    }

    #[derive(Debug, serde::Deserialize)]
    #[serde(untagged)]
    enum RemoteReleaseInner {
        #[allow(dead_code)] // Single-URL manifests; ours is always Static.
        Dynamic(ReleaseManifestPlatform),
        Static {
            platforms: HashMap<String, ReleaseManifestPlatform>,
        },
    }

    #[derive(Debug, serde::Deserialize)]
    struct RemoteRelease {
        #[serde(alias = "name", deserialize_with = "parse_version")]
        version: semver::Version,
        notes: Option<String>,
        pub_date: Option<String>,
        #[serde(flatten)]
        data: RemoteReleaseInner,
    }

    fn parse_version<'de, D: serde::Deserializer<'de>>(d: D) -> Result<semver::Version, D::Error> {
        let s = <String as serde::Deserialize>::deserialize(d)?;
        semver::Version::parse(s.trim_start_matches('v')).map_err(serde::de::Error::custom)
    }

    impl RemoteRelease {
        /// The plugin's `{os}-{arch}-{installer}` then `{os}-{arch}` lookup.
        fn lookup(&self, os: &str, installer: Option<&str>) -> Option<&ReleaseManifestPlatform> {
            let RemoteReleaseInner::Static { platforms } = &self.data else {
                return None;
            };
            let mut targets = Vec::new();
            if let Some(i) = installer {
                targets.push(format!("{os}-x86_64-{i}"));
            }
            targets.push(format!("{os}-x86_64"));
            targets.iter().find_map(|t| platforms.get(t))
        }
    }

    fn assets() -> Vec<(String, String)> {
        let windows = ["x64", "x86", "arm64"].map(|arch| {
            ["", "-standalone"].map(|kind| {
                let ext = if kind.is_empty() { "msi" } else { "exe" };
                format!("windows-{arch}{kind}.{ext}")
            })
        });
        let linux = ["x86_64", "aarch64"]
            .map(|arch| ["AppImage", "deb", "rpm"].map(|ext| format!("linux-{arch}.{ext}")));
        let names = windows
            .into_iter()
            .flatten()
            .chain(linux.into_iter().flatten());
        names
            .map(|n| format!("prismatic-2.0.0-{n}"))
            .map(|n| (n.clone(), format!("SIG-{n}")))
            .collect()
    }

    const BASE: &str = "https://github.com/Extreme-Hunt/prismatic/releases/download/v2.0.0";

    #[test]
    fn the_1_0_0_updater_parses_it_and_finds_its_install_type() {
        let manifest = build("v2.0.0", "Notes", "2026-12-22T12:00:00Z", BASE, &assets()).unwrap();
        let text = serde_json::to_string(&manifest).unwrap();
        let release: RemoteRelease = serde_json::from_str(&text).unwrap();
        assert_eq!(release.version, semver::Version::new(2, 0, 0));
        assert_eq!(release.notes.as_deref(), Some("Notes"));
        assert!(chrono::DateTime::parse_from_rfc3339(release.pub_date.as_deref().unwrap()).is_ok());

        let file = |os, installer| {
            let p = release.lookup(os, installer).expect("key found");
            let name = p
                .url
                .path_segments()
                .unwrap()
                .next_back()
                .unwrap()
                .to_string();
            assert_eq!(p.signature, format!("SIG-{name}"));
            name
        };
        // 1.0.0's setup program and standalone exe: no update (see above).
        assert!(release.lookup("windows", Some("nsis")).is_none());
        assert!(release.lookup("windows", None).is_none());
        assert_eq!(
            file("windows", Some("msi")),
            "prismatic-2.0.0-windows-x64.msi"
        );
        assert_eq!(
            file("linux", Some("appimage")),
            "prismatic-2.0.0-linux-x86_64.AppImage"
        );
        assert_eq!(
            file("linux", Some("deb")),
            "prismatic-2.0.0-linux-x86_64.deb"
        );
        assert_eq!(
            file("linux", Some("rpm")),
            "prismatic-2.0.0-linux-x86_64.rpm"
        );
        assert_eq!(file("linux", None), "prismatic-2.0.0-linux-x86_64.AppImage");
        assert_eq!(
            file("windows", Some("portable")),
            "prismatic-2.0.0-windows-x64-standalone.exe"
        );
    }

    #[test]
    fn shape_and_key_order() {
        let manifest = build(
            "2.0.0",
            "",
            "2026-12-22T12:00:00Z",
            &format!("{BASE}/"),
            &assets(),
        )
        .unwrap();
        let keys: Vec<&String> = manifest["platforms"].as_object().unwrap().keys().collect();
        let expected: Vec<&str> = KEYS.iter().map(|(k, _)| *k).collect();
        assert_eq!(keys, expected);
        assert_eq!(manifest["version"], "2.0.0");
        assert_eq!(
            manifest["platforms"]["windows-x86_64-msi"]["url"],
            format!("{BASE}/prismatic-2.0.0-windows-x64.msi")
        );
        let top: Vec<&String> = manifest.as_object().unwrap().keys().collect();
        assert_eq!(top, ["version", "notes", "pub_date", "platforms"]);
    }

    #[test]
    fn each_architecture_gets_its_own_files() {
        let manifest = build("2.0.0", "", "d", BASE, &assets()).unwrap();
        let file = |key: &str| {
            let url = manifest["platforms"][key]["url"].as_str().unwrap();
            url.strip_prefix(&format!("{BASE}/prismatic-2.0.0-"))
                .unwrap()
                .to_string()
        };
        assert_eq!(file("windows-i686-msi"), "windows-x86.msi");
        assert_eq!(
            file("windows-aarch64-portable"),
            "windows-arm64-standalone.exe"
        );
        assert_eq!(file("linux-aarch64-deb"), "linux-aarch64.deb");
        assert_eq!(file("linux-x86_64"), "linux-x86_64.AppImage");
    }

    #[test]
    fn a_missing_asset_fails() {
        let mut a = assets();
        a.retain(|(n, _)| !n.ends_with(".rpm"));
        let err = build("2.0.0", "", "d", BASE, &a).unwrap_err().to_string();
        assert!(err.contains("linux-x86_64-rpm"), "{err}");
    }

    #[test]
    fn a_bad_version_fails() {
        assert!(build("two", "", "d", BASE, &assets()).is_err());
    }

    #[test]
    fn reads_signatures_from_the_assets_dir() {
        let dir = std::env::temp_dir().join(format!("xtask-latest-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        for (name, sig) in assets() {
            std::fs::write(dir.join(&name), b"x").unwrap();
            std::fs::write(dir.join(format!("{name}.sig")), format!("{sig}\n")).unwrap();
        }
        let notes = dir.join("notes.md");
        std::fs::write(&notes, "Fixes\n").unwrap();
        let out = dir.join("out").with_extension("json");
        command(&Args {
            version: "2.0.0".into(),
            notes_file: Some(notes),
            base_url: BASE.into(),
            assets_dir: dir.clone(),
            out: out.clone(),
        })
        .unwrap();
        let release: RemoteRelease =
            serde_json::from_str(&std::fs::read_to_string(&out).unwrap()).unwrap();
        assert_eq!(release.notes.as_deref(), Some("Fixes"));
        assert_eq!(
            release.lookup("linux", Some("deb")).unwrap().signature,
            "SIG-prismatic-2.0.0-linux-x86_64.deb"
        );
        std::fs::remove_dir_all(&dir).ok();
    }
}
