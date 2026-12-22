// Hide the console window on Windows release builds.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main() -> eframe::Result {
    let icon = eframe::icon_data::from_png_bytes(prismatic::assets::APP_ICON_PNG)
        .expect("the bundled app icon is a valid PNG");
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("Prismatic")
            .with_app_id("com.extremehunt.prismatic")
            .with_inner_size([1280.0, 800.0])
            .with_min_inner_size([900.0, 600.0])
            .with_icon(icon),
        ..Default::default()
    };
    eframe::run_native(
        "Prismatic",
        options,
        Box::new(|cc| Ok(Box::new(prismatic::App::new(&cc.egui_ctx)))),
    )
}
