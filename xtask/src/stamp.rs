//! `xtask stamp`: records the package type in a copy of the `prismatic`
//! binary, so the updater knows how it was installed (see
//! `crates/prismatic/src/bundle.rs`). The packaging scripts run it on the
//! copy that goes into each package.

use anyhow::{bail, Context, Result};
use std::path::Path;

/// Must match `BUNDLE_TYPE_MARKER` in `crates/prismatic/src/bundle.rs`.
const PREFIX: &[u8] = b"__PRISMATIC_BUNDLE_TYPE_";
const UNSTAMPED: &[u8] = b"UNK";
const KINDS: [&str; 4] = ["MSI", "DEB", "RPM", "APP"];

pub fn command(kind: &str, binary: &Path) -> Result<()> {
    let mut data =
        std::fs::read(binary).with_context(|| format!("couldn't read {}", binary.display()))?;
    stamp(&mut data, kind).with_context(|| format!("couldn't stamp {}", binary.display()))?;
    // Truncates and rewrites in place, which keeps the permissions.
    std::fs::write(binary, data).with_context(|| format!("couldn't write {}", binary.display()))?;
    println!("stamped {} as {kind}", binary.display());
    Ok(())
}

fn stamp(data: &mut [u8], kind: &str) -> Result<()> {
    if !KINDS.contains(&kind) {
        bail!(
            "unknown package type `{kind}` (one of {})",
            KINDS.join(", ")
        );
    }
    let marker = [PREFIX, UNSTAMPED].concat();
    let found: Vec<usize> = data
        .windows(marker.len())
        .enumerate()
        .filter(|(_, w)| *w == marker)
        .map(|(i, _)| i)
        .collect();
    let [at] = found.as_slice() else {
        bail!(
            "expected one unstamped marker, found {}; was it stamped already?",
            found.len()
        );
    };
    let start = at + PREFIX.len();
    data[start..start + kind.len()].copy_from_slice(kind.as_bytes());
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stamps_once_and_keeps_the_rest() {
        let mut data = b"..__PRISMATIC_BUNDLE_TYPE_UNK..".to_vec();
        stamp(&mut data, "MSI").unwrap();
        assert_eq!(data, b"..__PRISMATIC_BUNDLE_TYPE_MSI..");
        assert!(stamp(&mut data, "DEB").is_err(), "already stamped");
    }

    #[test]
    fn refuses_unknown_types_and_unclear_binaries() {
        let one = b"__PRISMATIC_BUNDLE_TYPE_UNK".to_vec();
        assert!(stamp(&mut one.clone(), "NSS").is_err());
        assert!(stamp(&mut b"no marker".to_vec(), "MSI").is_err());
        assert!(stamp(&mut [one.clone(), one].concat(), "MSI").is_err());
    }

    #[test]
    fn the_app_declares_this_marker() {
        let source = include_str!("../../crates/prismatic/src/bundle.rs");
        let marker = String::from_utf8([PREFIX, UNSTAMPED].concat()).unwrap();
        assert!(source.contains(&format!("BUNDLE_TYPE_MARKER: [u8; 27] = *b\"{marker}\"")));
    }
}
