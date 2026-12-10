//! UDrawThis — векторный редактор для рисования, компаньон UKeyAnimate.

mod about;
mod app;
mod appearance;
mod brushes;
mod canvas;
mod canvas_render;
mod color;
mod color_text;
mod config;
mod doc_state;
mod edit;
mod effects_ui;
mod file_actions;
mod gradient;
mod guides;
mod i18n;
mod icons;
mod images;
mod layers_panel;
mod panels;
mod pathfinder;
mod picker;
mod recent;
mod settings;
mod shape_props;
mod swatches;
mod tabs;
mod theme;
mod toolbox;
mod transfer;
mod widgets;

use eframe::egui;

/// Идентификатор приложения: совпадает с flatpak и .desktop.
pub const APP_ID: &str = "io.github.ugeenalex.UDrawThis";

/// Иконка окна (на Wayland окружение берёт иконку из .desktop по `APP_ID`).
fn app_icon() -> egui::IconData {
    eframe::icon_data::from_png_bytes(include_bytes!("../../../data/icons/256.png")).unwrap_or_default()
}

fn main() -> eframe::Result {
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("warn")).init();

    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("UDrawThis")
            .with_app_id(APP_ID)
            .with_inner_size([1280.0, 800.0])
            .with_min_inner_size([640.0, 400.0])
            .with_icon(app_icon()),
        ..Default::default()
    };
    let files: Vec<std::path::PathBuf> = std::env::args_os().skip(1).map(std::path::PathBuf::from).collect();
    eframe::run_native("UDrawThis", options, Box::new(move |cc| Ok(Box::new(app::UDrawApp::new(cc, files)))))
}
