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
use eframe::egui::{self, Color32, Pos2, Rect, Sense, Stroke, Vec2};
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
}

impl Default for ColorUi {
    fn default() -> Self {
        Self {
            target: ColorTarget::Fill,
            picker: None,
            swatches: Swatches::load(),
            model: ColorModel::default(),
            library: Library::default(),
        }
    }
}

/// HSB: тон 0..360, насыщенность и яркость 0..1 — над каналами sRGB.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Hsb {
    pub h: f32,
    pub s: f32,
    pub b: f32,
}

impl Hsb {
    #[must_use]
    pub fn from_rgb([r, g, b]: [f32; 3]) -> Self {
        let max = r.max(g).max(b);
        let min = r.min(g).min(b);
        let delta = max - min;
        let h = if delta <= f32::EPSILON {
            0.0
        } else if (max - r).abs() <= f32::EPSILON {
            60.0 * ((g - b) / delta).rem_euclid(6.0)
        } else if (max - g).abs() <= f32::EPSILON {
            60.0 * ((b - r) / delta + 2.0)
        } else {
            60.0 * ((r - g) / delta + 4.0)
        };
        let s = if max <= f32::EPSILON { 0.0 } else { delta / max };
        Self { h, s, b: max }
    }

    #[must_use]
    pub fn to_rgb(self) -> [f32; 3] {
        let h = self.h.rem_euclid(360.0) / 60.0;
        let c = self.b * self.s;
        let x = c * (1.0 - (h.rem_euclid(2.0) - 1.0).abs());
        let m = self.b - c;
        // Сектор тона 0..5; `h` уже в 0..6.
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let [r, g, b] = match h as u32 {
            0 => [c, x, 0.0],
            1 => [x, c, 0.0],
            2 => [0.0, c, x],
            3 => [0.0, x, c],
            4 => [x, 0.0, c],
            _ => [c, 0.0, x],
        };
        [r + m, g + m, b + m]
    }
}

pub(crate) fn color32([r, g, b, a]: [f32; 4]) -> Color32 {
    let [r, g, b, a] = ud_model::Rgba::new(r, g, b, a).to_rgba8();
    Color32::from_rgba_unmultiplied(r, g, b, a)
}

pub(crate) fn from_rgba8([r, g, b, a]: [u8; 4]) -> [f32; 4] {
    let c = ud_model::Rgba::from_rgba8([r, g, b, a]);
    [c.r, c.g, c.b, c.a]
}

pub(crate) fn to_rgba8([r, g, b, a]: [f32; 4]) -> [u8; 4] {
    ud_model::Rgba::new(r, g, b, a).to_rgba8()
}

pub(crate) fn color32_rgb([r, g, b]: [f32; 3]) -> Color32 {
    color32([r, g, b, 1.0])
}

/// Сетка вершин с цветом `f(u, v)`: градиенты квадрата и полос.
pub(crate) fn paint_grid(painter: &egui::Painter, rect: Rect, nx: u32, ny: u32, f: impl Fn(f32, f32) -> Color32) {
    let mut mesh = egui::Mesh::default();
    #[allow(clippy::cast_precision_loss)]
    for j in 0..=ny {
        for i in 0..=nx {
            let (u, v) = (i as f32 / nx as f32, j as f32 / ny as f32);
            mesh.colored_vertex(rect.min + Vec2::new(u, v) * rect.size(), f(u, v));
        }
    }
    let row = nx + 1;
    for j in 0..ny {
        for i in 0..nx {
            let a = j * row + i;
            mesh.add_triangle(a, a + 1, a + row);
            mesh.add_triangle(a + 1, a + row + 1, a + row);
        }
    }
    painter.add(egui::Shape::mesh(mesh));
}

/// Шахматка под прозрачным цветом.
pub(crate) fn paint_checker(painter: &egui::Painter, rect: Rect) {
    let painter = painter.with_clip_rect(rect.intersect(painter.clip_rect()));
    painter.rect_filled(rect, 0.0, Color32::from_gray(255));
    let cell = 5.0;
    let mut y = rect.top();
    let mut row = 0;
    while y < rect.bottom() {
        let mut x = rect.left() + if row % 2 == 0 { 0.0 } else { cell };
        while x < rect.right() {
            painter.rect_filled(Rect::from_min_size(Pos2::new(x, y), Vec2::splat(cell)), 0.0, Color32::from_gray(204));
            x += cell * 2.0;
        }
        y += cell;
        row += 1;
    }
}

/// Образец цвета; `None` — «без цвета»: белый с красной диагональю.
pub fn paint_swatch(painter: &egui::Painter, rect: Rect, color: Option<[f32; 4]>, rounding: f32) {
    match color {
        Some(c) => {
            if c[3] < 1.0 {
                paint_checker(painter, rect);
            }
            painter.rect_filled(rect, rounding, color32(c));
        }
        None => {
            painter.rect_filled(rect, rounding, Color32::WHITE);
            let clip = painter.with_clip_rect(rect.intersect(painter.clip_rect()));
            clip.line_segment([rect.left_bottom(), rect.right_top()], Stroke::new(2.0, Color32::from_rgb(220, 40, 40)));
        }
    }
}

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
        ui.horizontal(|ui| {
            for t in [ColorTarget::Fill, ColorTarget::Stroke] {
                if ui.add(egui::Button::selectable(target == t, tr(t.label()))).clicked() {
                    app.color.target = t;
                }
            }
        });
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
        widgets::hint(ui, tr("Клик задаёт цвет выбранной цели, правый клик — удалить"));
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

    #[test]
    fn hsb_roundtrip() {
        for rgb in [[1.0, 0.0, 0.0], [0.2, 0.6, 0.4], [0.5, 0.5, 0.5], [0.0, 0.0, 1.0], [0.9, 0.1, 0.7]] {
            let back = Hsb::from_rgb(rgb).to_rgb();
            for (a, b) in rgb.iter().zip(back) {
                assert!((a - b).abs() < 1e-5, "{rgb:?} → {back:?}");
            }
        }
        let red = Hsb::from_rgb([0.82, 0.227, 0.227]);
        assert!(red.h.abs() < 0.5 && (red.s - 0.72).abs() < 0.01);
    }
}
