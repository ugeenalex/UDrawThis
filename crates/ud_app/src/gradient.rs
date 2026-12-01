//! Секция «Градиент» в «Свойствах»: линейная, радиальная или цилиндрическая
//! заливка и обводка выделенных фигур с опорными точками и прозрачностью.

use crate::app::UDrawApp;
use crate::appearance::ColorTarget;
use crate::i18n::tr;
use crate::icons;
use crate::widgets;
use eframe::egui::{self, Color32, Sense, Vec2};
use ud_model::command::SetStyle;
use ud_model::kurbo::{Rect, Shape};
use ud_model::{Command, Geometry, Gradient, GradientKind, GradientStop, Paint, Rgba, Style};

/// Высота полосы-превью градиента.
const PREVIEW_HEIGHT: f32 = 14.0;
/// Сколько участков в полосе-превью.
const PREVIEW_STEPS: usize = 48;
/// Предельное число опорных точек.
const MAX_STOPS: usize = 8;

const fn kind_name(kind: GradientKind) -> &'static str {
    match kind {
        GradientKind::Linear => "Линейный",
        GradientKind::Radial => "Радиальный",
        GradientKind::Cylinder => "Цилиндрический",
    }
}

/// Что пользователь сделал в секции за кадр.
enum Action {
    /// Залить цель градиентом из её текущего цвета.
    Apply,
    /// Вернуть сплошной цвет первой точки.
    Remove,
    /// Новые тип, угол и точки; `gesture` — правка ползунком (один шаг до отпускания).
    Set { kind: GradientKind, angle: f64, stops: Vec<GradientStop>, gesture: bool },
}

/// Краска цели у стиля: заливка или краска обводки.
fn target_paint(style: &Style, target: ColorTarget) -> Option<&Paint> {
    match target {
        ColorTarget::Fill => style.fill.as_ref(),
        ColorTarget::Stroke => style.stroke.as_ref().map(|s| &s.paint),
    }
}

fn first_gradient(app: &UDrawApp, target: ColorTarget) -> Option<Gradient> {
    app.selection.iter().find_map(|&id| target_paint(app.doc.doc.shape(id)?.1, target)?.gradient().cloned())
}

pub fn section(app: &mut UDrawApp, ui: &mut egui::Ui) {
    if !app.has_selection() {
        return;
    }
    let mut target = app.color.target;
    let current = first_gradient(app, target);
    let mut action = None;
    let buttons = |ui: &mut egui::Ui| {
        if current.is_some() && widgets::icon_button(ui, icons::TRASH, true, tr("Убрать градиент")).clicked()
        {
            action = Some(Action::Remove);
        }
        if widgets::icon_button(ui, icons::GRADIENT, true, tr("Залить градиентом")).clicked() {
            action = Some(Action::Apply);
        }
    };
    let mut body_action = None;
    widgets::section(ui, "gradient", tr("Градиент"), buttons, |ui| {
        widgets::prop_row(ui, tr("Применить к"), |ui| {
            for t in [ColorTarget::Fill, ColorTarget::Stroke] {
                ui.selectable_value(&mut target, t, tr(t.label()));
            }
        });
        match &current {
            Some(gradient) => body_action = editor(ui, gradient),
            None => widgets::hint(ui, tr("Градиент: кнопка справа в заголовке")),
        }
    });
    app.color.target = target;
    if let Some(action) = action.or(body_action) {
        apply(app, app.color.target, action);
    }
}

/// Тип, угол, полоса-превью и опорные точки; возвращает правку, если она была.
fn editor(ui: &mut egui::Ui, gradient: &Gradient) -> Option<Action> {
    let mut kind = gradient.kind;
    let mut angle = gradient.angle_deg();
    let mut stops = gradient.stops.clone();
    let mut changed = false;
    let mut gesture = false;

    widgets::prop_row(ui, tr("Тип"), |ui| {
        egui::ComboBox::from_id_salt("gradient-kind").selected_text(tr(kind_name(kind))).show_ui(ui, |ui| {
            for k in GradientKind::ALL {
                changed |= ui.selectable_value(&mut kind, k, tr(kind_name(k))).changed();
            }
        });
    });
    widgets::prop_row(ui, tr("Угол"), |ui| {
        let r = ui.add(egui::DragValue::new(&mut angle).range(-180.0..=180.0).suffix(" °").max_decimals(1));
        if r.changed() {
            changed = true;
            gesture = true;
        }
    });
    preview(ui, &Gradient { kind, stops: stops.clone(), ..gradient.clone() });

    let mut remove = None;
    for (i, stop) in stops.iter_mut().enumerate() {
        ui.horizontal(|ui| {
            let mut rgba = stop.color.to_rgba8();
            if ui.color_edit_button_srgba_unmultiplied(&mut rgba).changed() {
                stop.color = Rgba::from_rgba8(rgba);
                changed = true;
                gesture = true;
            }
            let mut percent = stop.offset * 100.0;
            if ui.add(egui::Slider::new(&mut percent, 0.0..=100.0).suffix(" %").fixed_decimals(0)).changed() {
                stop.offset = percent / 100.0;
                changed = true;
                gesture = true;
            }
            let can_remove = gradient.stops.len() > 2;
            if widgets::icon_button(ui, icons::TRASH, can_remove, tr("Удалить точку")).clicked() {
                remove = Some(i);
            }
        });
    }
    if let Some(i) = remove {
        stops.remove(i);
        changed = true;
    }
    ui.horizontal(|ui| {
        if ui.add_enabled(stops.len() < MAX_STOPS, egui::Button::new(tr("Добавить точку"))).clicked() {
            add_stop(&mut stops, gradient);
            changed = true;
        }
        if ui.button(tr("Развернуть")).clicked() {
            for stop in &mut stops {
                stop.offset = 1.0 - stop.offset;
            }
            stops.reverse();
            changed = true;
        }
    });
    changed.then_some(Action::Set { kind, angle, stops, gesture })
}

/// Новая точка в середине самого широкого промежутка, с цветом градиента в этом месте.
fn add_stop(stops: &mut Vec<GradientStop>, gradient: &Gradient) {
    stops.sort_by(|a, b| a.offset.total_cmp(&b.offset));
    let (offset, index) = stops
        .windows(2)
        .enumerate()
        .max_by(|(_, a), (_, b)| (a[1].offset - a[0].offset).total_cmp(&(b[1].offset - b[0].offset)))
        .map_or((0.5, stops.len()), |(i, w)| (f32::midpoint(w[0].offset, w[1].offset), i + 1));
    // Цвет берётся вдоль заданных точек, без отражения цилиндра.
    let plain = Gradient { kind: GradientKind::Linear, stops: stops.clone(), ..gradient.clone() };
    stops.insert(index, GradientStop { offset, color: plain.color_at(offset) });
}

/// Полоса с градиентом вдоль оси, поверх шахматки — чтобы была видна прозрачность.
fn preview(ui: &mut egui::Ui, gradient: &Gradient) {
    let (rect, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), PREVIEW_HEIGHT), Sense::hover());
    let painter = ui.painter_at(rect);
    let cell = PREVIEW_HEIGHT / 2.0;
    let mut x = rect.left();
    let mut column = 0;
    while x < rect.right() {
        for row in 0..2 {
            let shade = if (column + row) % 2 == 0 { 200 } else { 150 };
            let min = egui::pos2(x, rect.top() + cell * row as f32);
            painter.rect_filled(egui::Rect::from_min_size(min, Vec2::splat(cell)), 0.0, Color32::from_gray(shade));
        }
        x += cell;
        column += 1;
    }
    let mut mesh = egui::Mesh::default();
    for k in 0..=PREVIEW_STEPS {
        #[allow(clippy::cast_precision_loss)]
        let t = k as f32 / PREVIEW_STEPS as f32;
        let [r, g, b, a] = gradient.color_at(t).to_rgba8();
        let color = Color32::from_rgba_unmultiplied(r, g, b, a);
        let x = egui::lerp(rect.x_range(), t);
        mesh.colored_vertex(egui::pos2(x, rect.top()), color);
        mesh.colored_vertex(egui::pos2(x, rect.bottom()), color);
        if k > 0 {
            #[allow(clippy::cast_possible_truncation)]
            let i = (2 * k) as u32;
            mesh.add_triangle(i - 2, i - 1, i);
            mesh.add_triangle(i - 1, i, i + 1);
        }
    }
    painter.add(mesh);
}

/// Применяет правку к цели каждой редактируемой фигуры выделения.
fn apply(app: &mut UDrawApp, target: ColorTarget, action: Action) {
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
        .selection
        .iter()
        .filter(|&&id| doc.is_editable(id))
        .filter_map(|&id| {
            let (geometry, style) = doc.shape(id)?;
            let mut new = style.clone();
            // Градиент на фигуре без обводки включает обводку из настроек.
            if target == ColorTarget::Stroke && matches!(action, Action::Apply) && new.stroke.is_none() {
                new.stroke = Some(template.clone());
            }
            let bounds = target_bounds(geometry, &new, target);
            let paint = edited(target_paint(&new, target), bounds, &action, fallback)?;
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
fn target_bounds(geometry: &Geometry, style: &Style, target: ColorTarget) -> Rect {
    let bounds = geometry.to_bezpath().bounding_box();
    match (target, &style.stroke) {
        (ColorTarget::Stroke, Some(stroke)) => bounds.inflate(stroke.width / 2.0, stroke.width / 2.0),
        _ => bounds,
    }
}

/// Новая краска цели одной фигуры; `None` — фигуру не трогать.
fn edited(paint: Option<&Paint>, bounds: Rect, action: &Action, fallback: Rgba) -> Option<Paint> {
    match action {
        Action::Apply => {
            if paint.is_some_and(|p| p.gradient().is_some()) {
                return None;
            }
            let color = paint.and_then(Paint::solid).unwrap_or(fallback);
            let stops = Gradient::two_stops(color, color.with_alpha_factor(0.0));
            Some(Paint::Gradient(Gradient::fit(GradientKind::Linear, stops, bounds, 0.0)))
        }
        Action::Remove => Some(Paint::Solid(paint?.gradient()?.stops.first()?.color)),
        Action::Set { kind, angle, stops, .. } => {
            let old = paint?.gradient()?;
            let gradient = if old.kind != *kind {
                Gradient::fit(*kind, stops.clone(), bounds, *angle)
            } else if (old.angle_deg() - angle).abs() > 1e-6 {
                Gradient { stops: stops.clone(), ..old.clone() }.with_angle(*angle)
            } else {
                Gradient { stops: stops.clone(), ..old.clone() }
            };
            Some(Paint::Gradient(gradient))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ud_model::kurbo::{Point, Vec2 as KVec2};

    fn rect() -> Rect {
        Rect::new(0.0, 0.0, 100.0, 50.0)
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
        let set = |kind| Action::Set { kind, angle: moved.angle_deg(), stops: stops.clone(), gesture: false };
        let kept = edited(Some(&paint), rect(), &set(GradientKind::Linear), Rgba::BLACK).unwrap();
        assert_eq!(kept.gradient().unwrap().start, moved.start);
        let radial = edited(Some(&paint), rect(), &set(GradientKind::Radial), Rgba::BLACK).unwrap();
        assert_eq!(radial.gradient().unwrap().start, Point::new(50.0, 25.0));
    }
}
