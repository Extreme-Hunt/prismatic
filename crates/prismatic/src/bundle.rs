//! The install-type marker in packaged binaries, so the updater knows how
//! this copy was installed.
//!
//! `cargo xtask stamp` (run by the scripts in `packaging/`) searches the
//! built executable for the byte string `__PRISMATIC_BUNDLE_TYPE_UNK` and
//! overwrites its last three bytes with the package type: `MSI`, `DEB`,
//! `RPM` or `APP` (AppImage). An unstamped binary (the standalone exe, or
//! `cargo run`) keeps `UNK`.

// The bytes themselves, not a `&str`: nothing else in the binary may spell
// the whole marker (a separate prefix constant did, when the linker placed it
// before an "UNK"), or `stamp` can't tell which one is read.
#[used]
static BUNDLE_TYPE_MARKER: [u8; 27] = *b"__PRISMATIC_BUNDLE_TYPE_UNK";

/// The install type stamped in: `"MSI"`, `"DEB"`, `"RPM"`, `"APP"`, or
/// `"UNK"` when the binary was not packaged.
pub fn bundle_type() -> &'static str {
    // SAFETY: a valid, aligned, initialised static. Volatile, so the bytes are
    // read at run time and not taken from the unstamped source.
    let marker = unsafe { std::ptr::read_volatile(&BUNDLE_TYPE_MARKER) };
    match &marker[24..] {
        b"MSI" => "MSI",
        b"DEB" => "DEB",
        b"RPM" => "RPM",
        b"APP" => "APP",
        _ => "UNK",
    }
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
