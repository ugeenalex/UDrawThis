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
mod export_dialog;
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
#[cfg(target_os = "linux")]
mod tablet;
#[cfg(not(target_os = "linux"))]
#[path = "tablet_stub.rs"]
mod tablet;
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

/// Оконная система. winit 0.30 не понимает протокол планшетов Wayland
/// (`zwp_tablet_v2`), и перо в окне программы не работает совсем, а KWin 6.3+
/// и Mutter больше не подменяют перо мышью. Через XWayland перо приходит
/// обычным указателем, а нажим читается по XInput2 (`tablet.rs`).
/// `UDRAWTHIS_BACKEND=wayland|x11` перекрывает настройку.
#[cfg(target_os = "linux")]
fn window_backend(prefer_x11: bool) -> Option<eframe::EventLoopBuilderHook> {
    use winit::platform::wayland::EventLoopBuilderExtWayland as _;
    use winit::platform::x11::EventLoopBuilderExtX11 as _;
    let forced = std::env::var("UDRAWTHIS_BACKEND").ok();
    let has_x11 = std::env::var_os("DISPLAY").is_some();
    let has_wayland = std::env::var_os("WAYLAND_DISPLAY").is_some();
    match forced.as_deref() {
        Some("wayland") => Some(Box::new(|b| {
            b.with_wayland();
        })),
        Some("x11") => Some(Box::new(|b| {
            b.with_x11();
        })),
        _ if prefer_x11 && has_x11 && has_wayland => Some(Box::new(|b| {
            b.with_x11();
        })),
        _ => None,
    }
}

#[cfg(not(target_os = "linux"))]
const fn window_backend(_prefer_x11: bool) -> Option<eframe::EventLoopBuilderHook> {
    None
}

fn main() -> eframe::Result {
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("warn")).init();

    let config = config::AppConfig::load();
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("UDrawThis")
            .with_app_id(APP_ID)
            .with_inner_size([1280.0, 800.0])
            .with_min_inner_size([640.0, 400.0])
            .with_icon(app_icon()),
        event_loop_builder: window_backend(config.tablet_x11),
        wgpu_options: eframe::egui_wgpu::WgpuConfiguration {
            // По умолчанию eframe держит в очереди два кадра: штрих и значок
            // инструмента заметно отстают от курсора пера. Один кадр без ожидания
            // вертикальной развёртки (Mailbox/Immediate, если есть) — минимальная задержка;
            // egui перерисовывает только по вводу, так что лишних кадров нет.
            surface: eframe::egui_wgpu::SurfaceConfig {
                present_mode: eframe::wgpu::PresentMode::AutoNoVsync,
                desired_maximum_frame_latency: Some(1),
            },
            ..Default::default()
        },
        ..Default::default()
    };
    let files: Vec<std::path::PathBuf> = std::env::args_os().skip(1).map(std::path::PathBuf::from).collect();
    eframe::run_native("UDrawThis", options, Box::new(move |cc| Ok(Box::new(app::UDrawApp::new(cc, files)))))
}
