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
use ud_model::kurbo::{Point, Rect, Shape};
use ud_model::{Command, Geometry, ImageAsset, ImageId, Node, NodeId, Paint, Primitive, Style, Texture};

/// Большая сторона штампа текстурной кисти: штампов на мазке сотни, крупнее не нужно.
pub const STAMP_MAX_SIDE: u32 = 512;

/// Большая сторона текстуры заливки: рисунок на цвете пересчитывается при каждой правке.
const TEXTURE_MAX_SIDE: u32 = 2048;

fn image_dialog() -> rfd::FileDialog {
    rfd::FileDialog::new().add_filter(tr("Картинки"), uare_ui::import::RASTER)
}

impl UDrawApp {
    /// Диалог выбора картинки: прочитанная (уменьшенной до `max_side`) попадает в `then`.
    pub(crate) fn pick_picture(&mut self, max_side: u32, then: impl FnOnce(&mut Self, ImageAsset) + Send + 'static) {
        self.jobs.ask("Открываю…", image_dialog(), rfd::FileDialog::pick_file, move |path| {
            let asset = read_picture(&path, max_side);
            Box::new(move |app, _| match asset {
                Ok(asset) => then(app, asset),
                Err(err) => app.error(err),
            })
        });
    }

    /// Несколько картинок для кистей; нечитаемые пропускаются. Вторым — имя их каталога.
    pub(crate) fn pick_pictures(
        &mut self,
        max_side: u32,
        then: impl FnOnce(&mut Self, Vec<ImageAsset>, String) + Send + 'static,
    ) {
        self.jobs.ask("Открываю…", image_dialog(), rfd::FileDialog::pick_files, move |paths| {
            let dir = paths.first().and_then(|p| p.parent()?.file_name());
            let dir = dir.map_or_else(String::new, |n| n.to_string_lossy().into_owned());
            let (mut assets, mut error) = (Vec::new(), None);
            for path in &paths {
                match read_picture(path, max_side) {
                    Ok(asset) => assets.push(asset),
                    Err(err) => error = Some(err),
                }
            }
            Box::new(move |app, _| {
                then(app, assets, dir);
                if let Some(err) = error {
                    app.error(err);
                }
            })
        });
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
        self.pick_picture(ud_io::MAX_IMAGE_SIDE, move |app, asset| app.insert_picture(asset, target));
    }

    /// Картинка в слой `target` или, без него, новым референсом.
    fn insert_picture(&mut self, asset: ImageAsset, target: Option<NodeId>) {
        let (name, size) = (asset.name.clone(), asset.size());
        let image = self.doc.doc.add_image(asset);
        let doc = &self.doc.doc;
        let shape = picture_node(image, name, size, doc.canvas.width, doc.canvas.height);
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

/// Картинка из файла (уменьшенной до `max_side`) или готовый текст ошибки.
fn read_picture(path: &std::path::Path, max_side: u32) -> Result<ImageAsset, String> {
    let name = path.file_stem().map_or_else(|| tr("Картинка").to_owned(), |s| s.to_string_lossy().into_owned());
    // PNG и JPEG — как есть, остальные растровые форматы (общий импорт) — через PNG
    let read = || {
        let bytes = std::fs::read(path).map_err(|e| e.to_string())?;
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
    };
    read().map_err(|err| tf("Не удалось открыть картинку {}: {}", &[&path.display(), &err]))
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

/// Заливает выделенные фигуры картинкой; у залитых текстурой остаются цвет и его настройки.
fn fill_with_picture(app: &mut UDrawApp, asset: ImageAsset) {
    let size = asset.size();
    let image = app.doc.doc.add_image(asset);
    let [r, g, b, a] = app.settings.fill_color;
    let commands = restyle(app, |geometry, style| {
        let fitted = fitted_texture(image, size, geometry);
        style.fill = Some(Paint::Texture(match style.fill.as_ref() {
            Some(Paint::Texture(t)) => Texture { transform: fitted.transform, image, ..*t },
            fill => {
                let color = fill.and_then(Paint::preview_color).unwrap_or(ud_model::Rgba::new(r, g, b, a));
                Texture { color, ..fitted }
            }
        }));
    });
    app.execute_all(commands, None);
}

/// Текстура по габаритам фигуры: картинка один раз накрывает её по большей стороне.
fn fitted_texture(image: ImageId, (w, h): (u32, u32), geometry: &Geometry) -> Texture {
    let bounds = geometry.to_bezpath().bounding_box();
    let scale = (bounds.width() / f64::from(w.max(1))).max(bounds.height() / f64::from(h.max(1)));
    Texture::at(image, bounds.origin(), if scale > 1e-6 { scale } else { 1.0 })
}

/// Карточка «Текстура»: заливка картинкой в своих цветах или рисунком на выбранном цвете.
pub fn texture_section(app: &mut UDrawApp, ui: &mut egui::Ui) {
    if !app.selection.iter().any(|&id| app.doc.doc.is_editable(id)) {
        return;
    }
    let current = first_texture(app);
    let mut pick = false;
    let mut remove = false;
    let mut edited = current;
    let help = |ui: &mut egui::Ui| {
        uare_ui::controls::help(
            ui,
            tr(
                "Картинка повторяется по всей заливке. «Цвет» включён — от неё остаётся рисунок светотенью на выбранном цвете, «Насыщенность» — насколько он виден; выключен — свои цвета картинки.",
            ),
        );
    };
    let scope = (&app.selection, current.is_some());
    widgets::section_when(ui, "texture", tr("Текстура"), scope, help, |ui| {
        let Some(texture) = &mut edited else {
            // как у градиента: кнопка по ширине полей вместо подсказки
            widgets::prop_row(ui, "", |ui| {
                let button =
                    egui::Button::image_and_text(uare_ui::icons::image(icons::TEXTURE, ui), tr("Залить картинкой…"));
                let size = egui::Vec2::new(uare_ui::widgets::grid_span(ui), theme::FIELD_HEIGHT);
                pick |= ui.add_sized(size, button).clicked();
            });
            return;
        };
        let name = app.doc.doc.image(texture.image).map_or("", |a| a.name.as_str());
        widgets::prop_row(ui, tr("Картинка"), |ui| {
            // имя по ширине полей (обрезается многоточием), «заменить» и корзина — до края колонки
            let gap = ui.spacing().item_spacing.x;
            let span = uare_ui::widgets::grid_span(ui) + uare_ui::number::SLOT;
            let w = (span - (theme::ICON_BUTTON + gap) * 2.0).max(20.0);
            let text = theme::palette(ui.ctx()).text;
            let shown = uare_ui::widgets::label_truncated(ui, name, w, text).rect.width();
            ui.add_space((w - shown).max(0.0));
            pick |= widgets::icon_button(ui, uare_ui::icons::REPLACE, true, tr("Заменить картинку…")).clicked();
            remove |= widgets::icon_button(ui, icons::TRASH, true, tr("Убрать текстуру")).clicked();
        });
        widgets::prop_row(ui, tr("Цвет"), |ui| {
            let c = texture.color;
            let mut rgba = [c.r, c.g, c.b, c.a];
            // выбор цвета сам включает его
            if uare_ui::color::edit(ui, &mut rgba, false, true).changed() {
                texture.color = ud_model::Rgba::new(rgba[0], rgba[1], rgba[2], rgba[3]);
                texture.tinted = true;
            }
            ui.add_space(uare_ui::number::SLOT + 4.0);
            ui.add(uare_ui::controls::Switch::new(&mut texture.tinted, ""));
        });
        widgets::prop_row(ui, tr("Масштаб"), |ui| {
            let mut scale = texture.scale() * 100.0;
            let slider = uare_ui::number::Slider::new(&mut scale, 1.0..=1000.0).logarithmic(true).suffix(" %");
            if ui.add(slider.max_decimals(1).clamping(egui::SliderClamping::Edits)).changed() {
                *texture = texture.with_scale_rotation(scale / 100.0, texture.rotation_deg(), Point::ZERO);
            }
        });
        widgets::prop_row(ui, tr("Поворот"), |ui| {
            let mut angle = texture.rotation_deg();
            let slider = uare_ui::number::Slider::new(&mut angle, -180.0..=180.0).suffix(" °");
            if ui.add(slider.max_decimals(1)).changed() {
                *texture = texture.with_scale_rotation(texture.scale(), angle, Point::ZERO);
            }
        });
        let (label, value) = if texture.tinted {
            (tr("Насыщенность"), &mut texture.strength)
        } else {
            (tr("Непрозрачность"), &mut texture.opacity)
        };
        widgets::prop_row(ui, label, |ui| ui.add(uare_ui::number::Slider::new(value, 0.0..=1.0).percent()));
    });

    if pick {
        app.pick_picture(TEXTURE_MAX_SIDE, fill_with_picture);
        return;
    }
    if remove {
        let color = app.settings.fill_color;
        let commands = restyle(app, |_, style| {
            if let Some(t) = style.fill.as_ref().and_then(Paint::texture) {
                let plain = ud_model::Rgba::new(color[0], color[1], color[2], color[3]);
                style.fill = Some(Paint::Solid(if t.tinted { t.color } else { plain }));
            }
        });
        app.execute_all(commands, None);
        return;
    }
    if let (Some(new), Some(old)) = (edited, current)
        && new != old
    {
        // Масштаб и поворот — вокруг центра каждой фигуры, сдвиг текстуры у каждой свой.
        let turned = (new.scale() - old.scale()).abs() > 1e-9 || (new.rotation_deg() - old.rotation_deg()).abs() > 1e-9;
        let commands = restyle(app, |geometry, style| {
            if let Some(Paint::Texture(t)) = style.fill.clone() {
                let pivot = geometry.to_bezpath().bounding_box().center();
                let placed = if turned { t.with_scale_rotation(new.scale(), new.rotation_deg(), pivot) } else { t };
                let (transform, image) = (placed.transform, t.image);
                style.fill = Some(Paint::Texture(Texture { transform, image, ..new }));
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
