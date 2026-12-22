//! The installer-type marker that tauri-bundler patches into packaged
//! binaries, so the updater (Phase 5) knows how this copy was installed.
//!
//! tauri-bundler searches the built executable for the byte string
//! `__TAURI_BUNDLE_TYPE_VAR_UNK` and overwrites its last three bytes with
//! the package type: `NSS` (NSIS), `MSI`, `DEB`, `RPM` or `APP` (AppImage).
//! An unpatched binary (the standalone exe, or `cargo run`) keeps `UNK`.
//! The declaration mirrors `tauri-utils` so the bundler finds it the same way.

// `#[used]` keeps the static in the binary even though nothing names it at
// link time, and `static mut` stops the compiler from treating the string as
// a constant it may fold or merge (see tauri-apps/tauri#13812).
#[used]
static mut BUNDLE_TYPE_MARKER: &str = "__TAURI_BUNDLE_TYPE_VAR_UNK";

const PREFIX: &str = "__TAURI_BUNDLE_TYPE_VAR_";

/// The installer type patched in by the bundler: `"NSS"`, `"MSI"`, `"DEB"`,
/// `"RPM"`, `"APP"`, or `"UNK"` when the binary was not packaged.
pub fn bundle_type() -> &'static str {
    // SAFETY: the static is never written by Rust code; only the bundler
    // changes its bytes on disk, before the program runs.
    let marker: &'static str = unsafe { *std::ptr::addr_of!(BUNDLE_TYPE_MARKER) };
    // black_box: read the bytes at run time instead of a value known at
    // compile time, so a patched binary reports its real type.
    let marker = std::hint::black_box(marker);
    marker.strip_prefix(PREFIX).unwrap_or("UNK")
}

/// How this copy was installed, in words (Settings › About).
pub fn install_label(marker: &str, os: &str) -> &'static str {
    match (marker, os) {
        ("NSS", _) => "installed with the setup program",
        ("MSI", _) => "installed with the MSI package",
        ("DEB", _) => "Debian package",
        ("RPM", _) => "RPM package",
        ("APP", _) => "AppImage",
        (_, "windows") => "standalone exe",
        _ => "not packaged (built from source)",
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn unpatched_binary_reports_unknown() {
        assert_eq!(super::bundle_type(), "UNK");
    }

    #[test]
    fn install_labels() {
        use super::install_label;
        assert_eq!(install_label("UNK", "windows"), "standalone exe");
        assert_eq!(
            install_label("MSI", "windows"),
            "installed with the MSI package"
        );
        assert_eq!(install_label("APP", "linux"), "AppImage");
        assert_eq!(
            install_label("UNK", "linux"),
            "not packaged (built from source)"
        );
    }
}
