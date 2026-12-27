// Hide the console window on Windows release builds.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use prismatic::install::InstallKind;

fn main() -> eframe::Result {
    // For the packaging checks: prints the version and the install type
    // without opening a window.
    if std::env::args().nth(1).as_deref() == Some("--version") {
        println!(
            "Prismatic {} ({})",
            env!("CARGO_PKG_VERSION"),
            InstallKind::label(InstallKind::current())
        );
        return Ok(());
    }
    let config = prismatic::prefs::PrefsStore::platform().path();
    if let Some(dir) = config.as_deref().and_then(std::path::Path::parent) {
        prismatic::crash::install_hook(dir.to_path_buf());
    }
    let icon = eframe::icon_data::from_png_bytes(prismatic::assets::APP_ICON_PNG)
        .expect("the bundled app icon is a valid PNG");
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("Prismatic")
            .with_app_id("com.extremehunt.prismatic")
            .with_inner_size([1280.0, 800.0])
            .with_min_inner_size([900.0, 600.0])
            .with_icon(icon),
        // The default app menu's Quit would lose unsaved edits without asking;
        // app.rs handles Cmd+Q, Cmd+W and Cmd+M.
        #[cfg(target_os = "macos")]
        event_loop_builder: Some(Box::new(|builder| {
            use winit::platform::macos::EventLoopBuilderExtMacOS;
            builder.with_default_menu(false);
        })),
        ..Default::default()
    };
    eframe::run_native(
        "Prismatic",
        options,
        Box::new(|cc| Ok(Box::new(prismatic::App::new(&cc.egui_ctx)))),
    )
}
