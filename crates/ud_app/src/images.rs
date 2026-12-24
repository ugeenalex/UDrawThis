//! Картинки в документе: вставка картинки или референса из панели слоёв,
//! текстурная заливка выделенных фигур и картинка для текстурной кисти.

use crate::app::UDrawApp;
use crate::i18n::{tf, tr};
use crate::icons;
use crate::theme;
use crate::toolbox::ToolKind;
use crate::widgets;
use eframe::egui;
use ud_model::command::{AddNode, SetStyle};
use ud_model::kurbo::{Rect, Shape};
use ud_model::{Command, Geometry, ImageId, Node, NodeId, Paint, Primitive, Style, Texture};

/// Большая сторона штампа текстурной кисти: штампов на мазке сотни, крупнее не нужно.
pub const STAMP_MAX_SIDE: u32 = 512;

fn image_dialog() -> rfd::FileDialog {
    rfd::FileDialog::new().add_filter(tr("Картинки"), uare_ui::import::RASTER)
}

impl UDrawApp {
    /// Диалог выбора PNG/JPEG; картинка добавляется в документ (уменьшенной до `max_side`).
    pub(crate) fn import_image(&mut self, max_side: u32) -> Option<ImageId> {
        let path = image_dialog().pick_file()?;
        self.load_image(&path, max_side)
    }

    /// То же для нескольких файлов сразу; нечитаемые пропускаются. Вторым — имя их каталога.
    pub(crate) fn import_images(&mut self, max_side: u32) -> (Vec<ImageId>, String) {
        let paths = image_dialog().pick_files().unwrap_or_default();
        let dir = paths.first().and_then(|p| p.parent()?.file_name());
        let dir = dir.map_or_else(String::new, |n| n.to_string_lossy().into_owned());
        (paths.iter().filter_map(|p| self.load_image(p, max_side)).collect(), dir)
    }

    fn load_image(&mut self, path: &std::path::Path, max_side: u32) -> Option<ImageId> {
        let name = path.file_stem().map_or_else(|| tr("Картинка").to_owned(), |s| s.to_string_lossy().into_owned());
        // PNG и JPEG — как есть, остальные растровые форматы (общий импорт) — через PNG
        let asset = std::fs::read(path).map_err(|e| e.to_string()).and_then(|bytes| {
            let bytes = match uare_ui::import::extension(path).as_deref() {
                Some("png" | "jpg" | "jpeg") => bytes,
                _ => {
                    let img = uare_ui::import::decode_raster(&bytes).map_err(|e| tr(e.message()).to_owned())?;
                    let mut png = std::io::Cursor::new(Vec::new());
                    img.write_to(&mut png, uare_ui::image::ImageFormat::Png).map_err(|e| e.to_string())?;
                    png.into_inner()
                }
            };
            ud_io::decode_image(&name, bytes, max_side).map_err(|e| e.to_string())
        });
        match asset {
            Ok(asset) => Some(self.doc.doc.add_image(asset)),
            Err(err) => {
                self.error(tf("Не удалось открыть картинку {}: {}", &[&path.display(), &err]));
                None
            }
        }
    }

    /// «Добавить картинку» (в активный слой) или «Добавить референс» (новый
    /// полупрозрачный слой в самом низу, без экспорта). Картинка — прямоугольник
    /// с текстурной заливкой, вписанный в холст; после вставки она выделена.
    pub(crate) fn add_picture(&mut self, reference: bool) {
        let target = if reference { None } else { self.drawing_layer() };
        if !reference && target.is_none() {
            self.error(tr("Выберите слой, в который вставить картинку"));
            return;
        }
        let Some(image) = self.import_image(ud_io::MAX_IMAGE_SIDE) else { return };
        let doc = &self.doc.doc;
        let Some(asset) = doc.image(image) else { return };
        let shape = picture_node(image, asset.name.clone(), asset.size(), doc.canvas.width, doc.canvas.height);
        let group = ud_tools::next_group();
        let layer = match target {
            Some(layer) => layer,
            None => {
                let name = doc.unique_layer_name(tr("Референс"));
                self.execute_all(
                    vec![Box::new(AddNode::new("новый референс", Node::reference(name), None, Some(0)))],
                    Some(group),
                );
                self.doc.doc.layers()[0]
            }
        };
        let before = self.doc.doc.children_of(Some(layer)).to_vec();
        self.execute_all(vec![Box::new(AddNode::new("картинка", shape, Some(layer), None))], Some(group));
        let added: Vec<NodeId> =
            self.doc.doc.children_of(Some(layer)).iter().copied().filter(|id| !before.contains(id)).collect();
        // Сразу можно двигать и масштабировать.
        if let Some(tool) = self.tools.current() {
            tool.cancel();
        }
        self.tools.set_kind(ToolKind::Select);
        self.select(added);
    }
}

/// Прямоугольник с картинкой, вписанный в холст `width × height` по центру (без увеличения).
pub(crate) fn picture_node(image: ImageId, name: String, (w, h): (u32, u32), width: u32, height: u32) -> Node {
    let (w, h) = (f64::from(w.max(1)), f64::from(h.max(1)));
    let canvas = Rect::new(0.0, 0.0, f64::from(width), f64::from(height));
    let scale = (canvas.width() / w).min(canvas.height() / h).min(1.0);
    let rect = Rect::from_center_size(canvas.center(), (w * scale, h * scale));
    let style = Style {
        fill: Some(Paint::Texture(Texture::at(image, rect.origin(), scale))),
        stroke: None,
        ..Style::default()
    };
    Node::shape(name, Geometry::Primitive(Primitive::rect(rect)), style)
}

/// Текстуры выделенных фигур: правится первая, остальные получают те же значения.
pub(crate) fn first_texture(app: &UDrawApp) -> Option<Texture> {
    app.selected_shapes().into_iter().find_map(|id| app.doc.doc.shape(id)?.1.fill.as_ref()?.texture())
}

/// Команды, которые меняют заливку каждой редактируемой фигуры выделения.
fn restyle(app: &UDrawApp, mut edit: impl FnMut(&Geometry, &mut Style)) -> Vec<Box<dyn Command>> {
    let doc = &app.doc.doc;
    app.selected_shapes()
        .into_iter()
        .filter(|&id| doc.is_editable(id))
        .filter_map(|id| {
            let (geometry, style) = doc.shape(id)?;
            let mut new = style.clone();
            edit(geometry, &mut new);
            (new != *style).then(|| Box::new(SetStyle::new(id, new)) as Box<dyn Command>)
        })
        .collect()
}

/// Текстура по габаритам фигуры: картинка один раз накрывает её по большей стороне.
fn fitted_texture(image: ImageId, (w, h): (u32, u32), geometry: &Geometry) -> Texture {
    let bounds = geometry.to_bezpath().bounding_box();
    let scale = (bounds.width() / f64::from(w.max(1))).max(bounds.height() / f64::from(h.max(1)));
    Texture::at(image, bounds.origin(), if scale > 1e-6 { scale } else { 1.0 })
}

/// Секция «Текстура» в «Свойствах»: заливка картинкой и её масштаб, поворот, непрозрачность.
pub fn texture_section(app: &mut UDrawApp, ui: &mut egui::Ui) {
    if !app.selection.iter().any(|&id| app.doc.doc.is_editable(id)) {
        return;
    }
    let current = first_texture(app);
    let mut pick = false;
    let mut remove = false;
    // Масштаб (доля), поворот (°) и непрозрачность после правки в полях.
    let mut edited: Option<(f64, f64, f32)> = None;
    widgets::section(
        ui,
        "texture",
        tr("Текстура"),
        |_| {},
        |ui| {
            let Some(texture) = current else {
                // как у градиента: кнопка по ширине полей вместо подсказки
                widgets::prop_row(ui, "", |ui| {
                    let button = egui::Button::image_and_text(
                        uare_ui::icons::image(icons::TEXTURE, ui),
                        tr("Залить картинкой…"),
                    );
                    let size = egui::Vec2::new(uare_ui::widgets::grid_span(ui), theme::FIELD_HEIGHT);
                    if ui.add_sized(size, button).clicked() {
                        pick = true;
                    }
                });
                return;
            };
            let name = app.doc.doc.image(texture.image).map_or("", |a| a.name.as_str()).to_owned();
            widgets::prop_row(ui, tr("Картинка"), |ui| {
                // имя по ширине полей (обрезается многоточием), «заменить» — у края поля, корзина — в конце строки
                let gap = ui.spacing().item_spacing.x;
                let w = (uare_ui::widgets::grid_span(ui) - theme::ICON_BUTTON - gap).max(20.0);
                let text = theme::palette(ui.ctx()).text;
                let shown = uare_ui::widgets::label_truncated(ui, &name, w, text).rect.width();
                ui.add_space((w - shown - gap).max(0.0));
                if widgets::icon_button(ui, uare_ui::icons::REPLACE, true, tr("Заменить картинку…")).clicked()
                {
                    pick = true;
                }
                ui.add_space((uare_ui::number::SLOT + 4.0 - theme::ICON_BUTTON).max(0.0) + gap);
                if widgets::icon_button(ui, icons::TRASH, true, tr("Убрать текстуру")).clicked() {
                    remove = true;
                }
            });
            let mut scale = texture.scale() * 100.0;
            let mut rotation = texture.rotation_deg();
            let mut opacity = texture.opacity * 100.0;
            let changed = [
                widgets::prop_row(ui, tr("Масштаб"), |ui| {
                    let col = uare_ui::widgets::field_w(ui);
                    ui.add(widgets::value_field(&mut scale, 1.0..=10_000.0).suffix(" %").max_decimals(1).column(col))
                        .changed()
                }),
                widgets::prop_row(ui, tr("Поворот"), |ui| {
                    let col = uare_ui::widgets::field_w(ui);
                    ui.add(widgets::value_field(&mut rotation, -180.0..=180.0).suffix(" °").max_decimals(1).column(col))
                        .changed()
                }),
                widgets::prop_row(ui, tr("Непрозрачность"), |ui| {
                    ui.add(uare_ui::number::Slider::new(&mut opacity, 0.0..=100.0).suffix(" %").fixed_decimals(0))
                        .changed()
                }),
            ];
            if changed.contains(&true) {
                edited = Some((scale / 100.0, rotation, opacity / 100.0));
            }
        },
    );

    if pick && let Some(image) = app.import_image(ud_io::MAX_IMAGE_SIDE) {
        let size = app.doc.doc.image(image).map_or((1, 1), ud_model::ImageAsset::size);
        let commands = restyle(app, |geometry, style| {
            style.fill = Some(Paint::Texture(fitted_texture(image, size, geometry)));
        });
        app.execute_all(commands, None);
    }
    if remove {
        let color = app.settings.fill_color;
        let commands = restyle(app, |_, style| {
            if style.fill.as_ref().is_some_and(|p| p.texture().is_some()) {
                style.fill = Some(Paint::Solid(ud_model::Rgba::new(color[0], color[1], color[2], color[3])));
            }
        });
        app.execute_all(commands, None);
    }
    if let Some((scale, rotation, opacity)) = edited {
        // Масштаб и поворот — вокруг центра каждой фигуры, сдвиг текстуры у каждой свой.
        let commands = restyle(app, |geometry, style| {
            if let Some(Paint::Texture(t)) = style.fill.clone() {
                let pivot = geometry.to_bezpath().bounding_box().center();
                let t = t.with_scale_rotation(scale, rotation, pivot);
                style.fill = Some(Paint::Texture(Texture { opacity, ..t }));
            }
        });
        app.execute_ui_edit(commands);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn picture_fits_canvas_and_maps_texture_to_rect() {
        let mut doc = ud_model::Document::default();
        let px = ud_model::Pixels::new(1, 1, vec![0; 4]).unwrap();
        let image = doc.add_image(ud_model::ImageAsset::new("p", "png", std::sync::Arc::from(&b""[..]), px));
        let node = picture_node(image, "p".into(), (1000, 500), 512, 512);
        let ud_model::NodeKind::Shape { geometry, style } = node.kind else { panic!("фигура") };
        let rect = geometry.to_bezpath().bounding_box();
        assert!((rect.width() - 512.0).abs() < 1e-9 && (rect.height() - 256.0).abs() < 1e-9);
        let t = style.fill.as_ref().and_then(Paint::texture).unwrap();
        // Правый нижний пиксель картинки попадает в правый нижний угол прямоугольника.
        let corner = t.transform * ud_model::kurbo::Point::new(1000.0, 500.0);
        assert!((corner - rect.origin() - (rect.width(), rect.height()).into()).hypot() < 1e-9);
    }
}
