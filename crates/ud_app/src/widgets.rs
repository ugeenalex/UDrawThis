//! Компоненты интерфейса из §6 гайда UKeyAnimate.

use crate::icons;
use crate::theme::{self, HEADER_HEIGHT, ICON_BUTTON, ICON_SIZE, LABEL_WIDTH, LIST_ROW_HEIGHT, ROW_HEIGHT};
use eframe::egui::{self, Align2, Color32, CornerRadius, FontId, ImageSource, Rect, Sense, Stroke, Vec2, emath};
use std::ops::RangeInclusive;

/// Числовое поле со значением из документа. Диапазон ограничивает только ввод:
/// значение вне диапазона (плоская фигура, мелкая текстура) показывается как есть.
/// Подрезка при показе меняла бы значение без участия пользователя, поле каждый
/// кадр сообщало бы об изменении, и в истории копились бы пустые шаги отмены.
pub fn value_field<N: emath::Numeric>(value: &mut N, range: RangeInclusive<N>) -> egui::DragValue<'_> {
    egui::DragValue::new(value).range(range).clamp_existing_to_range(false)
}

/// Отступ содержимого панели слева и справа.
pub const PANEL_MARGIN: f32 = 10.0;

/// Полоса заголовка панели: фон `header`, слева полоса `accent` шириной 3.
pub fn panel_header(ui: &mut egui::Ui, title: &str) {
    let p = theme::palette(ui.ctx());
    let width = ui.available_width();
    let (rect, _) = ui.allocate_exact_size(Vec2::new(width, HEADER_HEIGHT), Sense::hover());
    let painter = ui.painter();
    painter.rect_filled(rect, 0.0, p.header);
    painter.rect_filled(Rect::from_min_size(rect.min, Vec2::new(3.0, rect.height())), 0.0, p.accent);
    painter.text(
        rect.left_center() + Vec2::new(PANEL_MARGIN + 2.0, 0.0),
        Align2::LEFT_CENTER,
        title,
        FontId::proportional(theme::TITLE_SIZE),
        p.text,
    );
}

/// Содержимое панели с полями §4: слева и справа 10, сверху 0.
pub fn panel_body<R>(ui: &mut egui::Ui, add: impl FnOnce(&mut egui::Ui) -> R) -> R {
    egui::Frame::new().inner_margin(egui::Margin { left: 10, right: 10, top: 6, bottom: 8 }).show(ui, add).inner
}

/// Кнопка-иконка секции или строки списка: без рамки, 24×24.
pub fn icon_button(ui: &mut egui::Ui, source: ImageSource<'static>, enabled: bool, tooltip: &str) -> egui::Response {
    let (rect, response) = ui.allocate_exact_size(Vec2::splat(ICON_BUTTON), Sense::click());
    paint_icon_button(ui, rect, source, enabled, true, &response);
    let response = response.on_hover_text(tooltip);
    if enabled { response } else { response.on_hover_cursor(egui::CursorIcon::NotAllowed) }
}

/// Рисует иконку в `rect`; `on` = false — переключатель выключен (полупрозрачный `text_weak`).
pub fn paint_icon_button(
    ui: &egui::Ui,
    rect: Rect,
    source: ImageSource<'static>,
    enabled: bool,
    on: bool,
    response: &egui::Response,
) {
    let p = theme::palette(ui.ctx());
    if enabled && response.hovered() {
        ui.painter().rect_filled(rect, CornerRadius::same(4), p.button_hover);
    }
    let tint = if !enabled {
        p.text_weak.gamma_multiply(0.5)
    } else if on {
        p.text
    } else {
        p.text_weak.gamma_multiply(theme::current(ui.ctx()).off_alpha())
    };
    let icon = Rect::from_center_size(rect.center(), Vec2::splat(ICON_SIZE));
    egui::Image::new(source).tint(tint).paint_at(ui, icon);
}

/// Кнопка-иконка в рамке для ряда действий (выравнивание): 36×26, фон `button`.
pub fn framed_icon_button(
    ui: &mut egui::Ui,
    source: ImageSource<'static>,
    enabled: bool,
    tooltip: &str,
) -> egui::Response {
    let p = theme::palette(ui.ctx());
    let (rect, response) = ui.allocate_exact_size(Vec2::new(36.0, 26.0), Sense::click());
    let fill = if enabled && response.hovered() { p.button_hover } else { p.button };
    ui.painter().rect(rect, CornerRadius::same(4), fill, Stroke::new(1.0, p.button_stroke), egui::StrokeKind::Inside);
    let tint = if enabled { p.text } else { p.text_weak.gamma_multiply(0.5) };
    egui::Image::new(source).tint(tint).paint_at(ui, Rect::from_center_size(rect.center(), Vec2::splat(ICON_SIZE)));
    let response = response.on_hover_text(tooltip);
    if enabled { response } else { response.on_hover_cursor(egui::CursorIcon::NotAllowed) }
}

/// Кнопка-иконка панели инструментов в рамке; выбранная — фон `selection`.
pub fn tool_button(ui: &mut egui::Ui, source: ImageSource<'static>, selected: bool, tooltip: &str) -> egui::Response {
    let p = theme::palette(ui.ctx());
    let size = Vec2::splat(32.0);
    let (rect, response) = ui.allocate_exact_size(size, Sense::click());
    let fill = if selected {
        p.selection
    } else if response.hovered() {
        p.button_hover
    } else {
        p.button
    };
    let stroke = if selected { Stroke::new(1.0, p.accent) } else { Stroke::NONE };
    ui.painter().rect(rect, CornerRadius::same(4), fill, stroke, egui::StrokeKind::Inside);
    let icon = Rect::from_center_size(rect.center(), Vec2::splat(18.0));
    egui::Image::new(source).tint(p.text).paint_at(ui, icon);
    response.on_hover_text(tooltip)
}

/// Секция: шеврон, заголовок, линия до края или до кнопок. Клик по строке сворачивает.
/// `buttons` рисуются справа в строке заголовка (справа налево).
pub fn section(
    ui: &mut egui::Ui,
    id: &str,
    title: &str,
    buttons: impl FnOnce(&mut egui::Ui),
    body: impl FnOnce(&mut egui::Ui),
) {
    let p = theme::palette(ui.ctx());
    let id = ui.make_persistent_id(id);
    let mut open = ui.data_mut(|d| *d.get_persisted_mut_or(id, true));
    let width = ui.available_width();
    let (rect, response) = ui.allocate_exact_size(Vec2::new(width, HEADER_HEIGHT), Sense::click());
    if response.clicked() {
        open = !open;
        ui.data_mut(|d| d.insert_persisted(id, open));
    }
    let chevron = if open { icons::CHEVRON_DOWN } else { icons::CHEVRON_RIGHT };
    let chevron_rect = Rect::from_center_size(rect.left_center() + Vec2::new(7.0, 0.0), Vec2::splat(14.0));
    egui::Image::new(chevron).tint(p.text_weak).paint_at(ui, chevron_rect);
    let galley = ui.painter().layout_no_wrap(title.to_owned(), FontId::proportional(theme::TITLE_SIZE), p.text);
    let text_pos = rect.left_center() + Vec2::new(24.0, -galley.size().y / 2.0);
    let text_right = text_pos.x + galley.size().x;
    ui.painter().galley(text_pos, galley, p.text);

    // Кнопки поверх строки заголовка, справа.
    let mut buttons_ui =
        ui.new_child(egui::UiBuilder::new().max_rect(rect).layout(egui::Layout::right_to_left(egui::Align::Center)));
    buttons(&mut buttons_ui);
    let buttons_left = buttons_ui.min_rect().left().min(rect.right());
    let line_end = if buttons_ui.min_rect().width() > 0.0 { buttons_left - 6.0 } else { rect.right() };
    if line_end > text_right + 8.0 {
        ui.painter().hline(text_right + 8.0..=line_end, rect.center().y, Stroke::new(1.0, p.separator));
    }

    if open {
        body(ui);
        ui.add_space(8.0);
    }
}

/// Строка свойства: подпись в колонке 104 (`text_weak`), справа содержимое.
pub fn prop_row<R>(ui: &mut egui::Ui, label: &str, add: impl FnOnce(&mut egui::Ui) -> R) -> R {
    let p = theme::palette(ui.ctx());
    ui.allocate_ui_with_layout(
        Vec2::new(ui.available_width(), ROW_HEIGHT),
        egui::Layout::left_to_right(egui::Align::Center),
        |ui| {
            ui.allocate_ui_with_layout(
                Vec2::new(LABEL_WIDTH, ROW_HEIGHT),
                egui::Layout::left_to_right(egui::Align::Center),
                |ui| {
                    ui.set_min_width(LABEL_WIDTH);
                    ui.label(egui::RichText::new(label).color(p.text_weak));
                },
            );
            add(ui)
        },
    )
    .inner
}

/// Фон строки списка (§6): `row` / `row_hover` / `selection`, линия снизу, полоса слева.
pub fn paint_list_row(ui: &egui::Ui, rect: Rect, hovered: bool, selected: bool, stripe: Color32) {
    let p = theme::palette(ui.ctx());
    let fill = if selected {
        p.selection
    } else if hovered {
        p.row_hover
    } else {
        p.row
    };
    let painter = ui.painter();
    painter.rect_filled(rect, 0.0, fill);
    painter.hline(rect.x_range(), rect.bottom() - 0.5, Stroke::new(1.0, p.bg));
    painter.rect_filled(Rect::from_min_size(rect.min, Vec2::new(4.0, rect.height())), 0.0, stripe);
}

/// Выделяет строку списка во всю ширину.
pub fn list_row(ui: &mut egui::Ui) -> (Rect, egui::Response) {
    ui.allocate_exact_size(Vec2::new(ui.available_width(), LIST_ROW_HEIGHT), Sense::click())
}

/// Слабый поясняющий текст.
pub fn hint(ui: &mut egui::Ui, text: &str) {
    let p = theme::palette(ui.ctx());
    ui.label(egui::RichText::new(text).color(p.text_weak));
}
