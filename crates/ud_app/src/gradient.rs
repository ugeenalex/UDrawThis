//! Секция «Градиент» в «Свойствах», как панель градиента Illustrator: полоса
//! с опорными точками (щелчок — новая точка, точку тянут вдоль полосы или вниз,
//! чтобы удалить), цвет и положение выбранной точки, тип, угол с круговой
//! ручкой и длина оси. Выбранная точка общая с инструментом «Градиент» на холсте.

use crate::app::UDrawApp;
use crate::appearance::ColorTarget;
use crate::i18n::tr;
use crate::icons;
use crate::picker::PickTarget;
use crate::theme;
use crate::widgets;
use eframe::egui::{self, Color32, Pos2, Rect, Sense, Stroke, Vec2};
use ud_model::command::SetStyle;
use ud_model::kurbo::Shape;
use ud_model::{Command, Geometry, Gradient, GradientKind, GradientStop, Paint, Rgba, Style};

/// Высота полосы градиента.
const RAMP_HEIGHT: f32 = 22.0;
/// Маркер опорной точки под полосой: ширина и высота.
const MARKER: Vec2 = Vec2::new(12.0, 14.0);
/// Сколько участков в полосе.
const RAMP_STEPS: u32 = 64;
/// Точку, утянутую ниже полосы на столько, удаляют.
const REMOVE_DRAG: f32 = 36.0;
/// Диаметр круговой ручки угла.
const DIAL: f32 = 28.0;

const fn kind_name(kind: GradientKind) -> &'static str {
    match kind {
        GradientKind::Linear => "Линейный",
        GradientKind::Radial => "Радиальный",
        GradientKind::Cylinder => "Цилиндрический",
    }
}

/// Правка градиента, которая применяется к каждой выделенной фигуре на её собственной оси.
#[derive(Clone, Debug, PartialEq)]
enum Edit {
    Stops(Vec<GradientStop>),
    Kind(GradientKind),
    Angle(f64),
    Length(f64),
    Reverse,
}

/// Что пользователь сделал в секции за кадр.
enum Action {
    /// Залить цель градиентом из её текущего цвета.
    Apply,
    /// Вернуть сплошной цвет первой точки.
    Remove,
    /// `gesture` — правка перетаскиванием (один шаг истории до отпускания).
    Set { edit: Edit, gesture: bool },
    /// Включить инструмент «Градиент» для правки на холсте.
    /// Открыть окно цвета для точки.
    PickColor(usize),
}

fn first_gradient(app: &UDrawApp, target: ColorTarget) -> Option<Gradient> {
    app.selected_shapes().into_iter().find_map(|id| target.gradient(app.doc.doc.shape(id)?.1).cloned())
}

/// Цвет точки `index` градиента цели; `None` — градиента или точки нет.
pub(crate) fn stop_color(app: &UDrawApp, target: ColorTarget, index: usize) -> Option<[f32; 4]> {
    let c = first_gradient(app, target)?.stops.get(index)?.color;
    Some([c.r, c.g, c.b, c.a])
}

/// Цвет точки из окна цвета: часть жеста, как правка в секции.
pub(crate) fn set_stop_color(app: &mut UDrawApp, target: ColorTarget, index: usize, [r, g, b, a]: [f32; 4]) {
    let Some(mut gradient) = first_gradient(app, target) else { return };
    let Some(stop) = gradient.stops.get_mut(index) else { return };
    stop.color = Rgba::new(r, g, b, a);
    app.tools.gradient_mut().set_active_stop(Some(index));
    apply(app, target, &Action::Set { edit: Edit::Stops(gradient.stops), gesture: true });
}

pub fn section(app: &mut UDrawApp, ui: &mut egui::Ui) {
    if !app.has_selection() {
        return;
    }
    let mut target = app.color.target;
    let current = first_gradient(app, target);
    // Выбранная точка общая с инструментом; `None` — не выбрана (поля показывают первую).
    let mut active =
        current.as_ref().and_then(|g| app.tools.gradient().active_stop().map(|i| i.min(g.stops.len() - 1)));
    let mut action = None;
    let mut body_action = None;
    let picking = match app.color.picker.as_ref().map(|p| p.target) {
        Some(PickTarget::Stop { target: t, index }) if t == target => Some(index),
        _ => None,
    };
    // раскрыта и тогда, когда градиент у другой цели: заливки или обводки
    let applied = app.selected_shapes().iter().filter_map(|&id| app.doc.doc.shape(id)).any(|(_, style)| {
        let stroke = style.stroke.as_ref().map(|s| &s.paint);
        [style.fill.as_ref(), stroke].into_iter().flatten().any(|p| p.gradient().is_some())
    });
    widgets::section_when(
        ui,
        "gradient",
        tr("Градиент"),
        (&app.selection, applied),
        |ui| {
            uare_ui::controls::help(
                ui,
                tr(
                    "Щелчок по полосе — новая точка; точку тяните вдоль полосы или вниз, чтобы удалить. Править на холсте — инструмент «Градиент» (G).",
                ),
            );
        },
        |ui| {
            widgets::prop_row(ui, tr("Применить"), |ui| {
                let opts = [ColorTarget::Fill, ColorTarget::Stroke].map(|t| (t, tr(t.label())));
                uare_ui::controls::segmented_grid(ui, &mut target, &opts);
            });
            match &current {
                // кнопка по ширине сегментов над ней
                None => widgets::prop_row(ui, "", |ui| {
                    let button = egui::Button::image_and_text(
                        uare_ui::icons::image(icons::GRADIENT, ui),
                        tr("Залить градиентом"),
                    );
                    let size = Vec2::new(uare_ui::widgets::grid_span(ui), theme::FIELD_HEIGHT);
                    if ui.add_sized(size, button).clicked() {
                        action = Some(Action::Apply);
                    }
                }),
                Some(gradient) => body_action = editor(ui, gradient, &mut active, picking),
            }
        },
    );
    app.color.target = target;
    if current.is_some() {
        app.tools.gradient_mut().set_active_stop(active);
    }
    match action.or(body_action) {
        Some(Action::PickColor(index)) => crate::picker::open_stop(app, app.color.target, index),
        Some(action) => apply(app, app.color.target, &action),
        None => {}
    }
}

/// Полоса с точками, поля выбранной точки, тип, угол и длина; возвращает правку, если она была.
fn editor(
    ui: &mut egui::Ui,
    gradient: &Gradient,
    active: &mut Option<usize>,
    picking: Option<usize>,
) -> Option<Action> {
    // полоса и справа корзина «удалить градиент» — как корзина точки в строке «Цвет»
    let mut action = None;
    ui.horizontal_top(|ui| {
        let width = ui.available_width() - uare_ui::widgets::TRAIL_W - ui.spacing().item_spacing.x;
        action = ramp(ui, gradient, active, width);
        ui.vertical(|ui| {
            ui.add_space(((RAMP_HEIGHT - theme::ICON_BUTTON) / 2.0).max(0.0));
            if widgets::icon_button(ui, icons::TRASH, true, tr("Удалить градиент")).clicked() {
                action = Some(Action::Remove);
            }
        });
    });
    let set = |edit, gesture| Some(Action::Set { edit, gesture });
    // Полоса могла добавить или удалить точку: поля ниже правят уже новые точки.
    let stops = match &action {
        Some(Action::Set { edit: Edit::Stops(stops), .. }) => stops.clone(),
        _ => gradient.stops.clone(),
    };
    let index = active.unwrap_or(0).min(stops.len() - 1);
    let stop = stops[index];
    let can_remove = stops.len() > 2;
    let mut remove = false;
    // корзина точки — в конце колонки подписи: справа от поля места под неё нет
    let trash = |ui: &mut egui::Ui| {
        remove = widgets::icon_button(ui, icons::TRASH, can_remove, tr("Удалить точку")).clicked() && can_remove;
    };
    uare_ui::widgets::row_tool(ui, tr("Цвет"), trash, |ui| {
        // Цвет точки правится в общем окне цвета: HEX/RGB, вставка, пипетка, образцы.
        // образец — во всю первую колонку сетки, положение — во второй
        let (rect, response) =
            ui.allocate_exact_size(Vec2::new(uare_ui::widgets::field_box_w(ui), theme::FIELD_HEIGHT), Sense::click());
        let c = stop.color;
        crate::color::paint_swatch(ui.painter(), rect, Some([c.r, c.g, c.b, c.a]), 4.0);
        let p = theme::palette(ui.ctx());
        let frame = if picking == Some(index) { p.accent } else { p.button_stroke };
        ui.painter().rect_stroke(rect, 4.0, Stroke::new(1.0, frame), egui::StrokeKind::Outside);
        if response.on_hover_text(tr("Выбрать цвет…")).clicked() {
            *active = Some(index);
            action = Some(Action::PickColor(index));
        }
        let mut percent = f64::from(stop.offset) * 100.0;
        // пробел между образцом и полем — как между колонками сетки
        ui.add_space(uare_ui::number::SLOT + 4.0);
        let field = widgets::value_field(&mut percent, 0.0..=100.0)
            .suffix(" %")
            .max_decimals(1)
            .speed(0.5)
            .column(uare_ui::widgets::field_w(ui));
        if ui.add(field).on_hover_text(tr("Положение")).changed() {
            let mut g = Gradient { stops: stops.clone(), ..gradient.clone() };
            #[allow(clippy::cast_possible_truncation)]
            let moved = g.move_stop(index, (percent / 100.0) as f32);
            *active = Some(moved);
            action = set(Edit::Stops(g.stops), true);
        }
    });
    if remove {
        let mut g = Gradient { stops: stops.clone(), ..gradient.clone() };
        g.remove_stop(index);
        *active = Some(index.saturating_sub(1));
        action = set(Edit::Stops(g.stops), false);
    }
    widgets::prop_row(ui, tr("Тип"), |ui| {
        let mut kind = gradient.kind;
        egui::ComboBox::from_id_salt("gradient-kind") // uare-ui: исключение — по просьбе: тип градиента списком
            .width(uare_ui::widgets::grid_span(ui))
            .selected_text(tr(kind_name(kind)))
            .show_ui(ui, |ui| {
                for k in GradientKind::ALL {
                    ui.selectable_value(&mut kind, k, tr(kind_name(k)));
                }
            });
        if kind != gradient.kind {
            action = set(Edit::Kind(kind), false);
        }
    });
    let mut reverse = false;
    // круг — в первой колонке, поле — во второй, «развернуть» — в конце колонки подписи
    uare_ui::widgets::row_tool(
        ui,
        tr("Угол"),
        |ui| reverse = widgets::icon_button(ui, icons::SWAP, true, tr("Развернуть")).clicked(),
        |ui| {
            let mut angle = gradient.angle_deg();
            let dial = angle_dial(ui, &mut angle);
            let col = uare_ui::widgets::field_w(ui);
            ui.add_space((col - DIAL).max(0.0));
            let field =
                ui.add(widgets::value_field(&mut angle, -180.0..=180.0).suffix(" °").max_decimals(1).column(col));
            if dial.changed() || field.changed() {
                action = set(Edit::Angle(angle), true);
            }
        },
    );
    if reverse {
        *active = active.map(|i| gradient.stops.len() - 1 - i.min(gradient.stops.len() - 1));
        action = set(Edit::Reverse, false);
    }
    widgets::prop_row(ui, tr("Длина"), |ui| {
        let mut length = gradient.length();
        let field = widgets::value_field(&mut length, 1.0..=100_000.0)
            .suffix(" px")
            .max_decimals(1)
            .column(uare_ui::widgets::field_w(ui));
        if ui.add(field).changed() {
            action = set(Edit::Length(length), true);
        }
    });
    action
}

/// Перетаскиваемая точка полосы между кадрами.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct RampDrag(usize);

/// Полоса градиента с маркерами точек: выбор, перенос, добавление и удаление.
fn ramp(ui: &mut egui::Ui, gradient: &Gradient, active: &mut Option<usize>, width: f32) -> Option<Action> {
    let size = Vec2::new(width, RAMP_HEIGHT + MARKER.y + 2.0);
    let (rect, response) = ui.allocate_exact_size(size, Sense::click_and_drag());
    // Маркеры на краях не должны вылезать за панель.
    let bar =
        Rect::from_min_size(rect.min, Vec2::new(rect.width(), RAMP_HEIGHT)).shrink2(Vec2::new(MARKER.x / 2.0, 0.0));
    let x_of = |offset: f32| egui::lerp(bar.x_range(), offset);
    #[allow(clippy::cast_possible_truncation)]
    let offset_of = |x: f32| f64::from(((x - bar.left()) / bar.width()).clamp(0.0, 1.0)) as f32;
    let marker_at = |pos: Pos2| {
        gradient
            .stops
            .iter()
            .rposition(|s| (pos.x - x_of(s.offset)).abs() <= MARKER.x / 2.0 + 1.0 && pos.y >= bar.bottom() - 2.0)
    };

    let id = response.id;
    let mut action = None;
    let edit = |g: Gradient, gesture| Some(Action::Set { edit: Edit::Stops(g.stops), gesture });
    // Маркер ищется там, где кнопку нажали: к началу протяжки указатель уже ушёл с него.
    if response.drag_started()
        && let Some(i) = ui.input(|inp| inp.pointer.press_origin()).and_then(&marker_at)
    {
        *active = Some(i);
        ui.data_mut(|d| d.insert_temp(id, RampDrag(i)));
    }
    let dragging = ui.data(|d| d.get_temp::<RampDrag>(id));
    if let (true, Some(RampDrag(i)), Some(pos)) = (response.dragged(), dragging, response.interact_pointer_pos()) {
        let mut g = gradient.clone();
        if pos.y > rect.bottom() + REMOVE_DRAG && g.remove_stop(i) {
            *active = Some(i.saturating_sub(1));
            ui.data_mut(|d| d.remove::<RampDrag>(id));
        } else {
            let index = g.move_stop(i, offset_of(pos.x));
            *active = Some(index);
            ui.data_mut(|d| d.insert_temp(id, RampDrag(index)));
        }
        action = edit(g, true);
    }
    if response.drag_stopped() {
        ui.data_mut(|d| d.remove::<RampDrag>(id));
    }
    if response.clicked()
        && let Some(pos) = response.interact_pointer_pos()
    {
        match marker_at(pos) {
            Some(i) => *active = Some(i),
            None => {
                let mut g = gradient.clone();
                *active = Some(g.insert_stop(offset_of(pos.x)));
                action = edit(g, false);
            }
        }
    }

    let painter = ui.painter_at(rect.expand(1.0));
    let plain = Gradient { kind: GradientKind::Linear, ..gradient.clone() };
    paint_bar(&painter, bar, &plain);
    let palette = theme::palette(ui.ctx());
    painter.rect_stroke(bar, 0.0, Stroke::new(1.0, palette.separator), egui::StrokeKind::Outside);
    for (i, stop) in gradient.stops.iter().enumerate() {
        let x = x_of(stop.offset);
        let top = bar.bottom() + 1.0;
        let (w, h) = (MARKER.x / 2.0, MARKER.y);
        // Домик остриём вверх, как в Illustrator.
        let shape = vec![
            Pos2::new(x, top),
            Pos2::new(x + w, top + 5.0),
            Pos2::new(x + w, top + h),
            Pos2::new(x - w, top + h),
            Pos2::new(x - w, top + 5.0),
        ];
        let [r, g, b, a] = stop.color.to_rgba8();
        let selected = *active == Some(i);
        let stroke = if selected { Stroke::new(2.0, palette.accent) } else { Stroke::new(1.0, palette.text_weak) };
        painter.add(egui::Shape::convex_polygon(shape, Color32::from_rgba_unmultiplied(r, g, b, a), stroke));
    }
    action
}

/// Полоса с градиентом поверх шахматки — чтобы была видна прозрачность.
fn paint_bar(painter: &egui::Painter, rect: Rect, gradient: &Gradient) {
    crate::color::paint_checker(painter, rect);
    crate::color::paint_grid(painter, rect, RAMP_STEPS, 1, |t, _| {
        let [r, g, b, a] = gradient.color_at(t).to_rgba8();
        Color32::from_rgba_unmultiplied(r, g, b, a)
    });
}

/// Круговая ручка угла: стрелка от центра по направлению оси (ось y вниз, как на холсте).
fn angle_dial(ui: &mut egui::Ui, angle: &mut f64) -> egui::Response {
    let (rect, mut response) = ui.allocate_exact_size(Vec2::splat(DIAL), Sense::click_and_drag());
    let center = rect.center();
    if (response.dragged() || response.clicked())
        && let Some(pos) = response.interact_pointer_pos()
        && pos.distance(center) > 2.0
    {
        let v = pos - center;
        let mut deg = f64::from(v.y.atan2(v.x)).to_degrees();
        if ui.input(|i| i.modifiers.shift) {
            deg = ud_tools::snap_angle_deg(deg);
        }
        if (deg - *angle).abs() > 1e-9 {
            *angle = deg;
            response.mark_changed();
        }
    }
    let palette = theme::palette(ui.ctx());
    let painter = ui.painter_at(rect.expand(1.0));
    let radius = DIAL / 2.0 - 1.0;
    let ring = if response.hovered() { palette.button_stroke } else { palette.separator };
    painter.circle(center, radius, palette.field, Stroke::new(1.0, ring));
    #[allow(clippy::cast_possible_truncation)]
    let dir = Vec2::angled(angle.to_radians() as f32);
    painter.line_segment([center, center + dir * (radius - 3.0)], Stroke::new(2.0, palette.accent));
    painter.circle_filled(center, 2.0, palette.text);
    response.on_hover_text(tr("Угол оси (Shift — шаг 15°)"))
}

/// Применяет правку к цели каждой редактируемой фигуры выделения.
fn apply(app: &mut UDrawApp, target: ColorTarget, action: &Action) {
    let template = app.settings.style(&app.doc.doc).stroke.unwrap_or_default();
    let fallback = {
        let c = match target {
            ColorTarget::Fill => app.settings.fill_color,
            ColorTarget::Stroke => app.settings.stroke_color,
        };
        Rgba::new(c[0], c[1], c[2], c[3])
    };
    let gesture = matches!(action, Action::Set { gesture: true, .. });
    let doc = &app.doc.doc;
    let commands: Vec<Box<dyn Command>> = app
        .selected_shapes()
        .into_iter()
        .filter(|&id| doc.is_editable(id))
        .filter_map(|id| {
            let (geometry, style) = doc.shape(id)?;
            let mut new = style.clone();
            // Градиент на фигуре без обводки включает обводку из настроек.
            if target == ColorTarget::Stroke && matches!(action, Action::Apply) && new.stroke.is_none() {
                new.stroke = Some(template.clone());
            }
            let bounds = target_bounds(geometry, &new, target);
            let paint = edited(target.paint(&new), bounds, action, fallback)?;
            match target {
                ColorTarget::Fill => new.fill = Some(paint),
                ColorTarget::Stroke => new.stroke.as_mut()?.paint = paint,
            }
            (new != *style).then(|| Box::new(SetStyle::new(id, new)) as Box<dyn Command>)
        })
        .collect();
    if commands.is_empty() {
        return;
    }
    if gesture { app.execute_ui_edit(commands) } else { app.execute_all(commands, None) }
}

/// Рамка, на которую ложится градиент: у обводки — вместе с её толщиной.
fn target_bounds(geometry: &Geometry, style: &Style, target: ColorTarget) -> ud_model::kurbo::Rect {
    let bounds = geometry.to_bezpath().bounding_box();
    match (target, &style.stroke) {
        (ColorTarget::Stroke, Some(stroke)) => bounds.inflate(stroke.width / 2.0, stroke.width / 2.0),
        _ => bounds,
    }
}

/// Новая краска цели одной фигуры; `None` — фигуру не трогать.
fn edited(paint: Option<&Paint>, bounds: ud_model::kurbo::Rect, action: &Action, fallback: Rgba) -> Option<Paint> {
    match action {
        Action::Apply => {
            if paint.is_some_and(|p| p.gradient().is_some()) {
                return None;
            }
            let stops = Gradient::seed_stops(paint, fallback);
            Some(Paint::Gradient(Gradient::fit(GradientKind::Linear, stops, bounds, 0.0)))
        }
        Action::Remove => Some(Paint::Solid(paint?.gradient()?.stops.first()?.color)),
        Action::Set { edit, .. } => {
            let old = paint?.gradient()?.clone();
            let gradient = match edit {
                Edit::Stops(stops) => Gradient { stops: stops.clone(), ..old },
                Edit::Kind(kind) if *kind != old.kind => {
                    let angle = old.angle_deg();
                    Gradient::fit(*kind, old.stops, bounds, angle)
                }
                Edit::Kind(_) => return None,
                Edit::Angle(angle) => old.with_angle(*angle),
                Edit::Length(length) => old.with_length(*length),
                Edit::Reverse => old.reversed(),
            };
            Some(Paint::Gradient(gradient))
        }
        Action::PickColor(_) => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ud_model::kurbo::{Point, Rect as KRect, Vec2 as KVec2};

    fn rect() -> KRect {
        KRect::new(0.0, 0.0, 100.0, 50.0)
    }

    fn set(edit: Edit) -> Action {
        Action::Set { edit, gesture: false }
    }

    #[test]
    fn apply_makes_fading_gradient_across_bounds() {
        let red = Rgba::new(1.0, 0.0, 0.0, 1.0);
        let paint = edited(Some(&Paint::Solid(red)), rect(), &Action::Apply, Rgba::BLACK).unwrap();
        let g = paint.gradient().unwrap();
        assert_eq!((g.start.x, g.end.x), (0.0, 100.0));
        assert_eq!(g.stops[1].color.a, 0.0);
        let back = edited(Some(&paint), rect(), &Action::Remove, Rgba::BLACK).unwrap();
        assert_eq!(back, Paint::Solid(red));
    }

    #[test]
    fn kind_change_refits_and_stop_edit_keeps_axis() {
        let stops = Gradient::two_stops(Rgba::BLACK, Rgba::WHITE);
        let base = Gradient::fit(GradientKind::Linear, stops, rect(), 0.0);
        let moved = Gradient { start: base.start + KVec2::new(5.0, 0.0), ..base };
        let paint = Paint::Gradient(moved.clone());
        let stops = Gradient::two_stops(Rgba::WHITE, Rgba::BLACK);
        let kept = edited(Some(&paint), rect(), &set(Edit::Stops(stops)), Rgba::BLACK).unwrap();
        assert_eq!(kept.gradient().unwrap().start, moved.start);
        let radial = edited(Some(&paint), rect(), &set(Edit::Kind(GradientKind::Radial)), Rgba::BLACK).unwrap();
        assert_eq!(radial.gradient().unwrap().start, Point::new(50.0, 25.0));
        let reversed = edited(Some(&paint), rect(), &set(Edit::Reverse), Rgba::BLACK).unwrap();
        assert_eq!(reversed.gradient().unwrap().stops[0].color, Rgba::WHITE);
    }
}
