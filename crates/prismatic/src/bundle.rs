//! The install-type marker in packaged binaries, so the updater knows how
//! this copy was installed.
//!
//! `cargo xtask stamp` (run by the scripts in `packaging/`) searches the
//! built executable for the byte string `__PRISMATIC_BUNDLE_TYPE_UNK` and
//! overwrites its last three bytes with the package type: `MSI`, `DEB`,
//! `RPM` or `APP` (AppImage). An unstamped binary (the standalone exe, or
//! `cargo run`) keeps `UNK`.

// `#[used]` keeps the static in the binary even though nothing names it at
// link time, and `static mut` stops the compiler from treating the string as
// a constant it may fold or merge (see tauri-apps/tauri#13812).
#[used]
static mut BUNDLE_TYPE_MARKER: &str = "__PRISMATIC_BUNDLE_TYPE_UNK";

const PREFIX: &str = "__PRISMATIC_BUNDLE_TYPE_";

/// The install type stamped in: `"MSI"`, `"DEB"`, `"RPM"`, `"APP"`, or
/// `"UNK"` when the binary was not packaged.
pub fn bundle_type() -> &'static str {
    // SAFETY: the static is never written by Rust code; only `xtask
    // stamp` changes its bytes on disk, before the program runs.
    let marker: &'static str = unsafe { *std::ptr::addr_of!(BUNDLE_TYPE_MARKER) };
    // black_box: read the bytes at run time instead of a value known at
    // compile time, so a stamped binary reports its real type.
    let marker = std::hint::black_box(marker);
    marker.strip_prefix(PREFIX).unwrap_or("UNK")
}

/// How this copy was installed, in words (Settings › About).
pub fn install_label(marker: &str, os: &str) -> &'static str {
    match (marker, os) {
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
    fn unstamped_binary_reports_unknown() {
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
