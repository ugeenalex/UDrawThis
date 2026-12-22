//! Цвет как в Photoshop и Illustrator: квадраты заливки и обводки внизу панели
//! инструментов, образцы и цвета документа. Окно выбора цвета — в [`crate::picker`].

use crate::app::UDrawApp;
use crate::appearance::{self, ColorTarget};
use crate::i18n::tr;
use crate::icons;
use crate::picker::{ColorModel, ColorPicker, Library};
use crate::swatches::Swatches;
use crate::theme;
use crate::widgets;
use eframe::egui::{self, Color32, Rect, Sense, Stroke, Vec2};
use ud_model::{Document, Paint, Rgba};

/// Состояние цвета в интерфейсе.
#[derive(Debug)]
pub struct ColorUi {
    /// Что правят образцы и диалог: заливка или обводка.
    pub target: ColorTarget,
    pub picker: Option<ColorPicker>,
    pub swatches: Swatches,
    /// Модель значения в окне цвета (HEX по умолчанию).
    pub model: ColorModel,
    /// Что показано под полями окна: цвета документа или образцы.
    pub library: Library,
    /// Окно только что закрыто щелчком: по той же цели повторно не открывается —
    /// щелчок по полю цвета при открытом окне его прячет, а не открывает заново.
    pub just_closed: Option<(crate::picker::PickTarget, std::time::Instant)>,
}

impl Default for ColorUi {
    fn default() -> Self {
        Self {
            target: ColorTarget::Fill,
            picker: None,
            swatches: Swatches::load(),
            model: ColorModel::default(),
            library: Library::default(),
            just_closed: None,
        }
    }
}

pub use uare_ui::color::{from_rgba8, paint_checker, paint_grid, paint_swatch, to_rgba8};

/// Добавляет цвет в образцы и сохраняет их.
pub(crate) fn add_swatch(app: &mut UDrawApp, color: [u8; 4]) {
    if app.color.swatches.add(color) {
        save_swatches(app);
    }
}

/// Удаляет образец `index` и сохраняет образцы.
pub(crate) fn remove_swatch(app: &mut UDrawApp, index: usize) {
    if index < app.color.swatches.colors.len() {
        app.color.swatches.colors.remove(index);
        save_swatches(app);
    }
}

fn save_swatches(app: &mut UDrawApp) {
    if let Err(err) = app.color.swatches.save() {
        app.error(format!("Не удалось сохранить образцы: {err}"));
    }
}

/// Сплошные цвета документа (заливки, обводки, точки градиентов) в порядке
/// отрисовки, без повторов, не больше `max`.
#[must_use]
pub(crate) fn document_colors(doc: &Document, max: usize) -> Vec<[u8; 4]> {
    let mut out: Vec<[u8; 4]> = Vec::new();
    let mut push = |c: Rgba| {
        let c = c.to_rgba8();
        if out.len() < max && !out.contains(&c) {
            out.push(c);
        }
    };
    for &layer in doc.layers() {
        doc.visit_shapes(layer, &mut |id, _| {
            let Some((_, style)) = doc.shape(id) else { return };
            for paint in [style.fill.as_ref(), style.stroke.as_ref().map(|s| &s.paint)].into_iter().flatten() {
                match paint {
                    Paint::Solid(c) => push(*c),
                    Paint::Gradient(g) => g.stops.iter().for_each(|s| push(s.color)),
                    Paint::Texture(_) => {}
                }
            }
        });
    }
    out
}

/// Квадраты заливки (слева сверху) и обводки (справа снизу) внизу панели
/// инструментов. Клик открывает выбор цвета, стрелка меняет их местами.
pub fn fill_stroke_squares(app: &mut UDrawApp, ui: &mut egui::Ui) {
    let p = theme::palette(ui.ctx());
    let (area, _) = ui.allocate_exact_size(Vec2::new(32.0, 36.0), Sense::hover());
    let square = Vec2::splat(20.0);
    let fill_rect = Rect::from_min_size(area.min, square);
    let stroke_rect = Rect::from_min_size(area.min + Vec2::new(12.0, 12.0), square);
    let swap_rect = Rect::from_min_size(area.min + Vec2::new(22.0, 0.0), Vec2::splat(10.0));
    let reset_rect = Rect::from_min_size(area.min + Vec2::new(0.0, 24.0), Vec2::splat(10.0));
    let shown = appearance::current(app);
    let target = app.color.target;

    let paint_fill = |ui: &egui::Ui| {
        paint_swatch(ui.painter(), fill_rect, shown.color(ColorTarget::Fill), 2.0);
        let frame = if target == ColorTarget::Fill { p.accent } else { p.button_stroke };
        ui.painter().rect_stroke(fill_rect, 2.0, Stroke::new(1.0, frame), egui::StrokeKind::Outside);
    };
    let paint_stroke = |ui: &egui::Ui| {
        paint_swatch(ui.painter(), stroke_rect, shown.color(ColorTarget::Stroke), 2.0);
        ui.painter().rect_filled(stroke_rect.shrink(6.0), 0.0, p.panel);
        let frame = if target == ColorTarget::Stroke { p.accent } else { p.button_stroke };
        ui.painter().rect_stroke(stroke_rect, 2.0, Stroke::new(1.0, frame), egui::StrokeKind::Outside);
        ui.painter().rect_stroke(stroke_rect.shrink(6.0), 0.0, Stroke::new(1.0, frame), egui::StrokeKind::Inside);
    };
    // Активный квадрат рисуется поверх.
    if target == ColorTarget::Fill {
        paint_stroke(ui);
        paint_fill(ui);
    } else {
        paint_fill(ui);
        paint_stroke(ui);
    }

    // Мини-квадраты «по умолчанию»: белая заливка, чёрная обводка.
    let mini = Vec2::splat(7.0);
    ui.painter().rect_filled(Rect::from_min_size(reset_rect.min + Vec2::splat(3.0), mini), 0.0, Color32::BLACK);
    ui.painter().rect_filled(Rect::from_min_size(reset_rect.min, mini), 0.0, Color32::WHITE);
    ui.painter().rect_stroke(
        Rect::from_min_size(reset_rect.min, mini),
        0.0,
        Stroke::new(1.0, Color32::BLACK),
        egui::StrokeKind::Inside,
    );
    egui::Image::new(icons::SWAP).tint(p.text).paint_at(ui, swap_rect);

    let hit = |rect: Rect, id: &str| ui.interact(rect, ui.make_persistent_id(id), Sense::click());
    let swap = hit(swap_rect, "swap").on_hover_text(tr("Поменять заливку и обводку (Shift+X)"));
    let reset = hit(reset_rect, "reset").on_hover_text(tr("Цвета по умолчанию (D)"));
    let fill = hit(fill_rect, "fill").on_hover_text(tr("Заливка — клик открывает выбор цвета (X — переключить)"));
    let stroke = hit(stroke_rect, "stroke").on_hover_text(tr("Обводка — клик открывает выбор цвета (X — переключить)"));
    let pointer = ui.ctx().pointer_interact_pos();
    if swap.clicked() {
        swap_colors(app);
    } else if reset.clicked() {
        reset_colors(app);
    } else if fill.clicked() || stroke.clicked() {
        // Квадраты перекрываются: в общей части выигрывает тот, что сверху (активный).
        let over = |r: Rect| pointer.is_some_and(|p| r.contains(p));
        let clicked = match target {
            ColorTarget::Fill if over(fill_rect) => ColorTarget::Fill,
            ColorTarget::Stroke if over(stroke_rect) => ColorTarget::Stroke,
            _ if over(fill_rect) => ColorTarget::Fill,
            _ => ColorTarget::Stroke,
        };
        crate::picker::open(app, clicked);
    }
}

/// Shift+X: заливка и обводка меняются местами.
pub fn swap_colors(app: &mut UDrawApp) {
    let before = appearance::current(app);
    let mut edit = before;
    edit.swap();
    appearance::apply(app, &before, &edit, appearance::EditKind::Step);
}

/// D: белая заливка и чёрная обводка.
pub fn reset_colors(app: &mut UDrawApp) {
    let before = appearance::current(app);
    let mut edit = before;
    edit.set_color(ColorTarget::Fill, Some([1.0, 1.0, 1.0, 1.0]));
    edit.set_color(ColorTarget::Stroke, Some([0.0, 0.0, 0.0, 1.0]));
    appearance::apply(app, &before, &edit, appearance::EditKind::Step);
}

/// Секция «Образцы»: клик задаёт цвет активной цели (заливки или обводки).
pub fn swatches_section(app: &mut UDrawApp, ui: &mut egui::Ui) {
    let shown = appearance::current(app);
    let target = app.color.target;
    let mut add = None;
    let buttons = |ui: &mut egui::Ui| {
        uare_ui::controls::help(ui, tr("Клик задаёт цвет выбранной цели, правый клик — удалить"));
        if widgets::icon_button(ui, icons::PLUS, shown.color(target).is_some(), tr("Добавить текущий цвет в образцы"))
            .clicked()
        {
            add = shown.color(target);
        }
    };
    let mut chosen: Option<Option<[f32; 4]>> = None;
    let mut removed = None;
    widgets::section(ui, "swatches", tr("Образцы"), buttons, |ui| {
        let p = theme::palette(ui.ctx());
        let mut t = target;
        let opts = [ColorTarget::Fill, ColorTarget::Stroke].map(|t| (t, tr(t.label())));
        if uare_ui::controls::segmented_full(ui, &mut t, &opts).changed() {
            app.color.target = t;
        }
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = Vec2::splat(4.0);
            let cell = Vec2::splat(20.0);
            let (rect, response) = ui.allocate_exact_size(cell, Sense::click());
            paint_swatch(ui.painter(), rect, None, 2.0);
            if response.on_hover_text(tr("Без цвета")).clicked() {
                chosen = Some(None);
            }
            for (i, &rgba) in app.color.swatches.colors.iter().enumerate() {
                let (rect, response) = ui.allocate_exact_size(cell, Sense::click());
                let color = from_rgba8(rgba);
                paint_swatch(ui.painter(), rect, Some(color), 2.0);
                if response.hovered() {
                    ui.painter().rect_stroke(rect, 2.0, Stroke::new(1.5, p.text), egui::StrokeKind::Outside);
                }
                let response = response.on_hover_text(crate::color_text::format_hex(rgba));
                if response.clicked() {
                    chosen = Some(Some(color));
                }
                response.context_menu(|ui| {
                    if ui.button(tr("Удалить образец")).clicked() {
                        removed = Some(i);
                        ui.close();
                    }
                });
            }
        });
    });
    if let Some(color) = add {
        add_swatch(app, to_rgba8(color));
    }
    if let Some(i) = removed {
        remove_swatch(app, i);
    }
    if let Some(color) = chosen {
        appearance::set_target_color(app, target, color);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ud_model::command::AddNode;
    use ud_model::{BezierPath, Geometry, History, Node, Style};

    #[test]
    fn document_colors_are_unique_and_capped() {
        let mut doc = Document::default();
        let mut history = History::default();
        let layer = doc.layers()[0];
        let red = Rgba::new(1.0, 0.0, 0.0, 1.0);
        for fill in [red, red, Rgba::new(0.0, 0.0, 1.0, 0.5)] {
            let style = Style { fill: Some(Paint::Solid(fill)), ..Style::default() };
            let node = Node::shape("s", Geometry::Bezier(BezierPath::default()), style);
            history.execute(&mut doc, Box::new(AddNode::new("", node, Some(layer), None))).unwrap();
        }
        // Красная заливка, чёрная обводка по умолчанию, полупрозрачная синяя.
        assert_eq!(document_colors(&doc, 10), vec![[255, 0, 0, 255], [0, 0, 0, 255], [0, 0, 255, 128]]);
        assert_eq!(document_colors(&doc, 2).len(), 2);
    }
}
