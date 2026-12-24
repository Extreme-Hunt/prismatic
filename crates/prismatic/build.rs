//! Embeds the app icon and version information in the Windows executable
//! (Explorer, the taskbar and installers show them). Nothing on other systems.

fn main() {
    let icon = "../../packaging/icons/icon.ico";
    println!("cargo:rerun-if-changed={icon}");
    println!("cargo:rerun-if-changed=build.rs");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    // The exe's imported DLLs come from System32 only, never from the current
    // or the exe's folder. 0x800 is LOAD_LIBRARY_SEARCH_SYSTEM32.
    if std::env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc") {
        println!("cargo:rustc-link-arg-bins=/DEPENDENTLOADFLAG:0x800");
    }
    let mut res = winresource::WindowsResource::new();
    res.set_icon(icon)
        .set("ProductName", "Prismatic")
        .set("FileDescription", "Prismatic")
        .set("CompanyName", "extremehunt")
        .set("OriginalFilename", "prismatic.exe")
        .set("InternalName", "prismatic")
        .set("LegalCopyright", "GPL-3.0-only");
    if let Err(e) = res.compile() {
        panic!("couldn't embed the Windows resources: {e}");
    }
}
