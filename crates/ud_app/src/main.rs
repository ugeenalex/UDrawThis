//! UDrawThis — векторный редактор для рисования, компаньон UKeyAnimate.

mod app;
mod canvas;
mod doc_state;
mod file_actions;
mod panels;
mod settings;
mod toolbox;

use eframe::egui;

/// Идентификатор приложения: совпадает с flatpak и .desktop.
pub const APP_ID: &str = "io.github.ugeenalex.UDrawThis";

fn main() -> eframe::Result {
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("warn")).init();

    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("UDrawThis")
            .with_app_id(APP_ID)
            .with_inner_size([1280.0, 800.0])
            .with_min_inner_size([640.0, 400.0]),
        ..Default::default()
    };
    let file = std::env::args_os().nth(1).map(std::path::PathBuf::from);
    eframe::run_native("UDrawThis", options, Box::new(move |cc| Ok(Box::new(app::UDrawApp::new(cc, file)))))
}
