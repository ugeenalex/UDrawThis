//! UDrawThis — векторный редактор для рисования, компаньон UKeyAnimate.

mod app;
mod canvas;
mod editor;
mod panels;
mod viewport;

/// Идентификатор приложения: совпадает с id flatpak и .desktop-файлом.
pub const APP_ID: &str = "io.github.ugeenalex.UDrawThis";

fn main() -> eframe::Result {
    env_logger::Builder::from_env(
        env_logger::Env::default().default_filter_or("warn,udrawthis=info"),
    )
    .init();

    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("UDrawThis")
            .with_app_id(APP_ID)
            .with_inner_size([1280.0, 800.0])
            .with_min_inner_size([640.0, 400.0]),
        renderer: eframe::Renderer::Wgpu,
        ..Default::default()
    };
    eframe::run_native(
        "UDrawThis",
        options,
        Box::new(|cc| Ok(Box::new(app::UDrawApp::new(cc)))),
    )
}
