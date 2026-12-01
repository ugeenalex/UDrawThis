//! Цвет как в Photoshop и Illustrator: квадраты заливки и обводки внизу панели
//! инструментов, диалог выбора цвета (HSB/RGB/hex) и образцы.

use crate::app::UDrawApp;
use crate::appearance::{self, ColorTarget};
use crate::i18n::tr;
use crate::icons;
use crate::swatches::Swatches;
use crate::theme;
use crate::widgets;
use eframe::egui::{self, Color32, Pos2, Rect, Sense, Stroke, Vec2};

/// Состояние цвета в интерфейсе.
#[derive(Debug)]
pub struct ColorUi {
    /// Что правят образцы и диалог: заливка или обводка.
    pub target: ColorTarget,
    pub picker: Option<ColorPicker>,
    pub swatches: Swatches,
}

impl Default for ColorUi {
    fn default() -> Self {
        Self { target: ColorTarget::Fill, picker: None, swatches: Swatches::load() }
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

fn color32([r, g, b, a]: [f32; 4]) -> Color32 {
    let [r, g, b, a] = ud_model::Rgba::new(r, g, b, a).to_rgba8();
    Color32::from_rgba_unmultiplied(r, g, b, a)
}

fn from_rgba8([r, g, b, a]: [u8; 4]) -> [f32; 4] {
    let c = ud_model::Rgba::from_rgba8([r, g, b, a]);
    [c.r, c.g, c.b, c.a]
}

fn to_rgba8([r, g, b, a]: [f32; 4]) -> [u8; 4] {
    ud_model::Rgba::new(r, g, b, a).to_rgba8()
}

fn hex([r, g, b, _]: [u8; 4]) -> String {
    format!("{r:02X}{g:02X}{b:02X}")
}

fn parse_hex(text: &str) -> Option<[u8; 3]> {
    let t = text.trim().trim_start_matches('#');
    let v = u32::from_str_radix(t, 16).ok().filter(|_| t.len() == 6)?;
    let [_, r, g, b] = v.to_be_bytes();
    Some([r, g, b])
}

/// Диалог выбора цвета для заливки или обводки.
#[derive(Clone, Debug)]
pub struct ColorPicker {
    target: ColorTarget,
    /// Цвет на момент открытия («текущий»).
    current: Option<[f32; 4]>,
    hsb: Hsb,
    alpha: f32,
    hex: String,
}

/// Чем закончился кадр диалога.
enum PickerAction {
    None,
    Apply(Option<[f32; 4]>),
    Close,
    AddSwatch([f32; 4]),
}

impl ColorPicker {
    #[must_use]
    pub fn new(target: ColorTarget, current: Option<[f32; 4]>, fallback: [f32; 4]) -> Self {
        let [r, g, b, a] = current.unwrap_or(fallback);
        let mut picker = Self { target, current, hsb: Hsb::from_rgb([r, g, b]), alpha: a, hex: String::new() };
        picker.sync_hex();
        picker
    }

    fn rgba(&self) -> [f32; 4] {
        let [r, g, b] = self.hsb.to_rgb();
        [r, g, b, self.alpha]
    }

    fn sync_hex(&mut self) {
        self.hex = hex(to_rgba8(self.rgba()));
    }

    fn set_rgb8(&mut self, [r, g, b]: [u8; 3]) {
        let [r, g, b, _] = from_rgba8([r, g, b, 255]);
        let hsb = Hsb::from_rgb([r, g, b]);
        // У серого тон не определён — оставляем прежний, чтобы ползунок не прыгал.
        self.hsb = if hsb.s <= f32::EPSILON || hsb.b <= f32::EPSILON { Hsb { h: self.hsb.h, ..hsb } } else { hsb };
    }

    fn ui(&mut self, ui: &mut egui::Ui) -> PickerAction {
        let mut action = PickerAction::None;
        let before = (self.hsb, self.alpha);
        ui.horizontal_top(|ui| {
            ui.vertical(|ui| {
                self.sv_square(ui);
                ui.add_space(6.0);
                self.alpha_strip(ui);
            });
            self.hue_strip(ui);
            ui.add_space(8.0);
            ui.vertical(|ui| {
                self.previews(ui);
                ui.add_space(6.0);
                self.fields(ui);
            });
            ui.add_space(8.0);
            ui.vertical(|ui| {
                ui.set_width(150.0);
                let full = |ui: &mut egui::Ui, text: &str| ui.add_sized([150.0, 28.0], egui::Button::new(tr(text)));
                if full(ui, "OK").clicked() {
                    action = PickerAction::Apply(Some(self.rgba()));
                }
                if full(ui, "Отмена").clicked() {
                    action = PickerAction::Close;
                }
                if full(ui, "В образцы").clicked() {
                    action = PickerAction::AddSwatch(self.rgba());
                }
                if full(ui, "Без цвета").on_hover_text(tr("Выключить заливку или обводку")).clicked()
                {
                    action = PickerAction::Apply(None);
                }
            });
        });
        if (self.hsb, self.alpha) != before {
            self.sync_hex();
        }
        action
    }

    /// Квадрат насыщенности (по горизонтали) и яркости (по вертикали).
    fn sv_square(&mut self, ui: &mut egui::Ui) {
        let (rect, response) = ui.allocate_exact_size(Vec2::splat(220.0), Sense::click_and_drag());
        let hue = self.hsb.h;
        paint_grid(ui.painter(), rect, 16, 16, |u, v| color32_rgb(Hsb { h: hue, s: u, b: 1.0 - v }.to_rgb()));
        if let Some(pos) = response.interact_pointer_pos() {
            let t = (pos - rect.min) / rect.size();
            self.hsb.s = t.x.clamp(0.0, 1.0);
            self.hsb.b = 1.0 - t.y.clamp(0.0, 1.0);
        }
        let marker = rect.min + Vec2::new(self.hsb.s, 1.0 - self.hsb.b) * rect.size();
        let ring = if self.hsb.b > 0.5 && self.hsb.s < 0.5 { Color32::BLACK } else { Color32::WHITE };
        ui.painter().circle_stroke(marker, 6.0, Stroke::new(1.5, ring));
    }

    /// Полоса тона справа от квадрата.
    fn hue_strip(&mut self, ui: &mut egui::Ui) {
        let (rect, response) = ui.allocate_exact_size(Vec2::new(18.0, 220.0), Sense::click_and_drag());
        paint_grid(ui.painter(), rect, 1, 36, |_, v| color32_rgb(Hsb { h: 360.0 * v, s: 1.0, b: 1.0 }.to_rgb()));
        if let Some(pos) = response.interact_pointer_pos() {
            self.hsb.h = (360.0 * (pos.y - rect.top()) / rect.height()).clamp(0.0, 359.99);
        }
        let y = rect.top() + rect.height() * self.hsb.h / 360.0;
        let p = theme::palette(ui.ctx());
        ui.painter().rect_stroke(
            Rect::from_min_max(Pos2::new(rect.left() - 2.0, y - 2.0), Pos2::new(rect.right() + 2.0, y + 2.0)),
            1.0,
            Stroke::new(1.5, p.text),
            egui::StrokeKind::Middle,
        );
    }

    /// Полоса прозрачности под квадратом.
    fn alpha_strip(&mut self, ui: &mut egui::Ui) {
        let (rect, response) = ui.allocate_exact_size(Vec2::new(220.0, 14.0), Sense::click_and_drag());
        paint_checker(ui.painter(), rect);
        let [r, g, b] = self.hsb.to_rgb();
        paint_grid(ui.painter(), rect, 16, 1, |u, _| color32([r, g, b, u]));
        if let Some(pos) = response.interact_pointer_pos() {
            self.alpha = ((pos.x - rect.left()) / rect.width()).clamp(0.0, 1.0);
        }
        let x = rect.left() + rect.width() * self.alpha;
        let p = theme::palette(ui.ctx());
        ui.painter().rect_stroke(
            Rect::from_min_max(Pos2::new(x - 2.0, rect.top() - 2.0), Pos2::new(x + 2.0, rect.bottom() + 2.0)),
            1.0,
            Stroke::new(1.5, p.text),
            egui::StrokeKind::Middle,
        );
        response.on_hover_text(tr("Непрозрачность"));
    }

    /// «Новый» сверху, «текущий» снизу, как в Photoshop.
    fn previews(&self, ui: &mut egui::Ui) {
        let p = theme::palette(ui.ctx());
        let weak = |ui: &mut egui::Ui, text: &str| ui.label(egui::RichText::new(tr(text)).color(p.text_weak));
        weak(ui, "новый");
        let (rect, _) = ui.allocate_exact_size(Vec2::new(96.0, 72.0), Sense::hover());
        let (top, bottom) = rect.split_top_bottom_at_fraction(0.5);
        paint_swatch(ui.painter(), top, Some(self.rgba()), 0.0);
        paint_swatch(ui.painter(), bottom, self.current, 0.0);
        ui.painter().rect_stroke(rect, 0.0, Stroke::new(1.0, p.separator), egui::StrokeKind::Outside);
        weak(ui, "текущий");
    }

    fn fields(&mut self, ui: &mut egui::Ui) {
        /// Поле канала HSB/альфы: значение хранится в долях, показывается в `k` раз больше.
        fn scaled(ui: &mut egui::Ui, v: &mut f32, max: f32, prefix: &str, suffix: &str, k: f32) {
            let mut shown = *v * k;
            let field = egui::DragValue::new(&mut shown).range(0.0..=max * k).prefix(prefix).suffix(suffix);
            if ui.add(field.max_decimals(0)).changed() {
                *v = shown / k;
            }
        }
        let mut rgb = to_rgba8(self.rgba());
        let mut rgb_changed = false;
        egui::Grid::new("picker-fields").num_columns(2).spacing([8.0, 6.0]).show(ui, |ui| {
            scaled(ui, &mut self.hsb.h, 359.0, "H ", " °", 1.0);
            rgb_changed |= ui.add(egui::DragValue::new(&mut rgb[0]).prefix("R ")).changed();
            ui.end_row();
            scaled(ui, &mut self.hsb.s, 1.0, "S ", " %", 100.0);
            rgb_changed |= ui.add(egui::DragValue::new(&mut rgb[1]).prefix("G ")).changed();
            ui.end_row();
            scaled(ui, &mut self.hsb.b, 1.0, "B ", " %", 100.0);
            rgb_changed |= ui.add(egui::DragValue::new(&mut rgb[2]).prefix("B ")).changed();
            ui.end_row();
            scaled(ui, &mut self.alpha, 1.0, "A ", " %", 100.0);
            let hex_field = egui::TextEdit::singleline(&mut self.hex)
                .desired_width(72.0)
                .prefix("#")
                .font(egui::TextStyle::Monospace);
            if ui.add(hex_field).changed()
                && let Some(rgb8) = parse_hex(&self.hex)
            {
                self.set_rgb8(rgb8);
            }
            ui.end_row();
        });
        if rgb_changed {
            self.set_rgb8([rgb[0], rgb[1], rgb[2]]);
        }
    }
}

fn color32_rgb([r, g, b]: [f32; 3]) -> Color32 {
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

/// Открывает диалог для заливки или обводки и делает её целью образцов.
pub fn open_picker(app: &mut UDrawApp, target: ColorTarget) {
    let shown = appearance::current(app);
    app.color.target = target;
    app.color.picker = Some(ColorPicker::new(target, shown.color(target), shown.raw_color(target)));
}

/// Окно выбора цвета, если открыто.
pub fn picker_window(app: &mut UDrawApp, ctx: &egui::Context) {
    let Some(picker) = &mut app.color.picker else { return };
    let title = format!("{}: {}", tr("Выбор цвета"), tr(picker.target.label()).to_lowercase());
    let mut open = true;
    let mut action = PickerAction::None;
    egui::Window::new(title)
        .open(&mut open)
        .collapsible(false)
        .resizable(false)
        .pivot(egui::Align2::CENTER_CENTER)
        .default_pos(ctx.content_rect().center())
        .show(ctx, |ui| action = picker.ui(ui));
    let target = picker.target;
    match action {
        PickerAction::Apply(color) => {
            app.color.picker = None;
            appearance::set_target_color(app, target, color);
        }
        PickerAction::Close => app.color.picker = None,
        PickerAction::AddSwatch(color) => add_swatch(app, color),
        PickerAction::None if !open => app.color.picker = None,
        PickerAction::None => {}
    }
}

fn add_swatch(app: &mut UDrawApp, color: [f32; 4]) {
    if app.color.swatches.add(to_rgba8(color))
        && let Err(err) = app.color.swatches.save()
    {
        app.error(format!("Не удалось сохранить образцы: {err}"));
    }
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
        open_picker(app, clicked);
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
                let response = response.on_hover_text(format!("#{}", hex(rgba)));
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
        add_swatch(app, color);
    }
    if let Some(i) = removed {
        app.color.swatches.colors.remove(i);
        if let Err(err) = app.color.swatches.save() {
            app.error(format!("Не удалось сохранить образцы: {err}"));
        }
    }
    if let Some(color) = chosen {
        appearance::set_target_color(app, target, color);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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

    #[test]
    fn hex_parsing() {
        assert_eq!(parse_hex("#D13A3A"), Some([0xD1, 0x3A, 0x3A]));
        assert_eq!(parse_hex("d13a3a"), Some([0xD1, 0x3A, 0x3A]));
        assert_eq!(parse_hex("D13A3"), None);
        assert_eq!(hex([0xD1, 0x3A, 0x3A, 255]), "D13A3A");
    }
}
