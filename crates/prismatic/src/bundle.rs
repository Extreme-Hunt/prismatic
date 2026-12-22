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

#[cfg(test)]
mod tests {
    #[test]
    fn unpatched_binary_reports_unknown() {
        assert_eq!(super::bundle_type(), "UNK");
    }
}
