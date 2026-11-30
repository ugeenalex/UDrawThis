//! Иконки интерфейса — Tabler Icons (MIT, `assets/icons/LICENSE-tabler`).
//! SVG перекрашены в белый, цвет задаётся оттенком (`tint`) при выводе.

use eframe::egui::{self, ImageSource, include_image};

pub const SELECT: ImageSource<'static> = include_image!("../../../assets/icons/pointer.svg");
pub const NODES: ImageSource<'static> = include_image!("../../../assets/icons/vector.svg");
pub const PENCIL: ImageSource<'static> = include_image!("../../../assets/icons/pencil.svg");
pub const PEN: ImageSource<'static> = include_image!("../../../assets/icons/ballpen.svg");
pub const BSPLINE: ImageSource<'static> = include_image!("../../../assets/icons/vector-spline.svg");
pub const FILL: ImageSource<'static> = include_image!("../../../assets/icons/bucket-droplet.svg");
pub const BRUSH: ImageSource<'static> = include_image!("../../../assets/icons/brush.svg");
pub const RECTANGLE: ImageSource<'static> = include_image!("../../../assets/icons/square.svg");
pub const ELLIPSE: ImageSource<'static> = include_image!("../../../assets/icons/circle.svg");
pub const TRIANGLE: ImageSource<'static> = include_image!("../../../assets/icons/triangle.svg");
pub const PAN: ImageSource<'static> = include_image!("../../../assets/icons/hand-stop.svg");
pub const EYE: ImageSource<'static> = include_image!("../../../assets/icons/eye.svg");
pub const EYE_OFF: ImageSource<'static> = include_image!("../../../assets/icons/eye-off.svg");
pub const LOCK: ImageSource<'static> = include_image!("../../../assets/icons/lock.svg");
pub const LOCK_OPEN: ImageSource<'static> = include_image!("../../../assets/icons/lock-open.svg");
pub const PLUS: ImageSource<'static> = include_image!("../../../assets/icons/plus.svg");
pub const TRASH: ImageSource<'static> = include_image!("../../../assets/icons/trash.svg");
pub const UP: ImageSource<'static> = include_image!("../../../assets/icons/arrow-up.svg");
pub const DOWN: ImageSource<'static> = include_image!("../../../assets/icons/arrow-down.svg");
pub const COPY: ImageSource<'static> = include_image!("../../../assets/icons/copy.svg");

/// Иконка заданного размера в цвете текста.
pub fn image(ui: &egui::Ui, source: ImageSource<'static>, size: f32) -> egui::Image<'static> {
    egui::Image::new(source).fit_to_exact_size(egui::vec2(size, size)).tint(ui.visuals().text_color())
}

/// Кнопка-иконка (с выделением, если `selected`).
pub fn button(ui: &mut egui::Ui, source: ImageSource<'static>, selected: bool, tooltip: &str) -> egui::Response {
    let img = image(ui, source, 16.0);
    ui.add(egui::Button::selectable(selected, img)).on_hover_text(tooltip)
}
