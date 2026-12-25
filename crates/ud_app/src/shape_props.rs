//! Секция «Фигура» в «Свойствах»: число углов и сведение к центру у многоугольника,
//! скругление углов у прямоугольника и многоугольника.
//!
//! Нарисованная фигура сразу выделена, и секция правит её при любом инструменте;
//! правка заодно становится параметрами следующих фигур. Без выделения секция
//! задаёт параметры новых фигур инструмента «Прямоугольник» или «Треугольник».
//! Один угол скругляется в «Редакторе точек»: щелчок по вершине выбирает её,
//! и здесь появляется строка этого угла.

use crate::app::UDrawApp;
use crate::i18n::{tf, tr};
use crate::toolbox::ToolKind;
use crate::widgets;
use eframe::egui;
use ud_model::command::SetGeometry;
use ud_model::{Geometry, MAX_PINCH, MAX_SIDES, NodeId, Primitive};

/// Наибольший радиус ползунка параметров новых фигур: размер фигуры ещё неизвестен.
const MAX_NEW_RADIUS: f64 = 200.0;

/// Правки, общие для выделенной фигуры и параметров новых.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct ShapeEdit {
    sides: Option<u8>,
    pinch: Option<f64>,
    /// Радиус всех углов.
    radius: Option<f64>,
    /// Радиус выбранного угла.
    corner: Option<f64>,
}

pub fn section(app: &mut UDrawApp, ui: &mut egui::Ui) {
    let kind = app.tools.kind();
    if let Some((id, prim)) = edited_primitive(app) {
        let help = |ui: &mut egui::Ui| {
            uare_ui::controls::help(
                ui,
                tr(
                    "Один угол: «Редактор точек» (A), щелчок по вершине и её кружок. Углы скруглены по-разному — «Скругление» показывает первый. «Сжатие» больше нуля — звезда.",
                ),
            );
        };
        // скругление, стороны и лучи — то, что в фигуре настроено; у простого прямоугольника нечего
        let applied =
            matches!(prim, Primitive::Polygon { .. }) || (0..prim.corner_count()).any(|i| prim.corner_radius(i) > 0.0);
        widgets::section_when(ui, "shape", tr("Фигура"), (id, applied), help, |ui| selected(app, ui, id, &prim));
    } else if matches!(kind, ToolKind::Rectangle | ToolKind::Triangle) {
        let help = |ui: &mut egui::Ui| {
            uare_ui::controls::help(ui, tr("Параметры новых фигур. «Сжатие» больше нуля — звезда."));
        };
        // выбранный инструмент и есть то, что сейчас настраивают
        widgets::section_when(ui, "shape", tr("Фигура"), (kind, true), help, |ui| defaults(app, ui, kind));
    }
}

/// Фигура с выбранной вершиной или единственная выделенная фигура-примитив с углами.
fn edited_primitive(app: &UDrawApp) -> Option<(NodeId, Primitive)> {
    let id = match (app.active_corner(), app.selection.as_slice()) {
        (Some((id, _)), _) | (None, &[id]) => id,
        _ => return None,
    };
    let Some((Geometry::Primitive(prim), _)) = app.doc.doc.shape(id) else { return None };
    (prim.corner_count() > 0 && app.doc.doc.is_editable(id)).then(|| (id, prim.clone()))
}

fn selected(app: &mut UDrawApp, ui: &mut egui::Ui, id: NodeId, prim: &Primitive) {
    let picked = app.active_corner().filter(|&(c, _)| c == id).map(|(_, i)| i);
    let mut edit = ShapeEdit::default();
    if let Primitive::Polygon { sides, pinch, .. } = *prim {
        polygon_rows(ui, sides, pinch, &mut edit);
    }
    let all = prim.uniform_corner_radius().unwrap_or_else(|| prim.corner_radius(0));
    edit.radius = radius_row(ui, tr("Скругление"), tr("Скругление всех углов"), all, prim.max_corner_radius(None));
    if let Some(i) = picked {
        let label = tf("Угол {}", &[&(i + 1)]);
        let tip = tr("Скругление угла, выбранного в «Редакторе точек»");
        edit.corner = radius_row(ui, &label, tip, prim.corner_radius(i), prim.max_corner_radius(Some(i)));
    }
    if edit == ShapeEdit::default() {
        return;
    }
    let mut next = prim.clone();
    if let Some(sides) = edit.sides {
        next.set_sides(sides);
    }
    if let Some(pinch) = edit.pinch {
        next.set_pinch(pinch);
    }
    let mut label = "параметры фигуры";
    if let Some(radius) = edit.radius {
        next.set_corner_radius(None, radius);
        label = "скругление";
    }
    if let (Some(radius), Some(i)) = (edit.corner, picked) {
        next.set_corner_radius(Some(i), radius);
        label = "скругление";
    }
    if next != *prim {
        remember(app, &next);
        app.execute_ui_edit(vec![Box::new(SetGeometry::labeled(id, Geometry::Primitive(next), label))]);
    }
}

/// Параметры отредактированной фигуры становятся параметрами следующих фигур её инструмента.
fn remember(app: &mut UDrawApp, prim: &Primitive) {
    let radius = prim.uniform_corner_radius().unwrap_or_else(|| prim.corner_radius(0));
    let settings = &mut app.settings;
    match *prim {
        Primitive::Rect { .. } => settings.rect_corner = radius,
        Primitive::Polygon { sides, pinch, .. } => {
            settings.polygon.sides = sides;
            settings.polygon.pinch = pinch;
            settings.polygon.corner = radius;
        }
        Primitive::Ellipse { .. } => {}
    }
}

fn defaults(app: &mut UDrawApp, ui: &mut egui::Ui, kind: ToolKind) {
    let mut edit = ShapeEdit::default();
    let rectangle = kind == ToolKind::Rectangle;
    let params = app.settings.shape_params(rectangle);
    if !rectangle {
        polygon_rows(ui, params.sides, params.pinch, &mut edit);
    }
    edit.radius = radius_row(ui, tr("Скругление"), tr("Скругление всех углов"), params.corner, MAX_NEW_RADIUS);
    let settings = &mut app.settings;
    if let Some(sides) = edit.sides {
        settings.polygon.sides = sides.clamp(3, MAX_SIDES);
    }
    if let Some(pinch) = edit.pinch {
        settings.polygon.pinch = pinch.clamp(0.0, MAX_PINCH);
    }
    if let Some(radius) = edit.radius {
        if rectangle {
            settings.rect_corner = radius.max(0.0);
        } else {
            settings.polygon.corner = radius.max(0.0);
        }
    }
}

/// «Углы» и «Сжатие».
fn polygon_rows(ui: &mut egui::Ui, sides: u8, pinch: f64, edit: &mut ShapeEdit) {
    widgets::prop_row(ui, tr("Углы"), |ui| {
        let mut value = sides;
        let slider = uare_ui::number::Slider::new(&mut value, 3..=MAX_SIDES).clamping(egui::SliderClamping::Edits);
        if ui.add(slider).on_hover_text(tr("Число углов многоугольника")).changed() {
            edit.sides = Some(value);
        }
    });
    widgets::prop_row(ui, tr("Сжатие"), |ui| {
        let mut percent = pinch * 100.0;
        let slider = uare_ui::number::Slider::new(&mut percent, 0.0..=MAX_PINCH * 100.0)
            .clamping(egui::SliderClamping::Edits)
            .suffix(" %")
            .fixed_decimals(0);
        if ui.add(slider).changed() {
            edit.pinch = Some(percent / 100.0);
        }
    });
}

/// Ползунок радиуса скругления; `Some` — новое значение, если его поменяли.
/// Значение больше `max` (фигуру уменьшили) показывается как есть, без подрезки.
fn radius_row(ui: &mut egui::Ui, label: &str, tip: &str, radius: f64, max: f64) -> Option<f64> {
    widgets::prop_row(ui, label, |ui| {
        let mut value = radius;
        let slider = uare_ui::number::Slider::new(&mut value, 0.0..=max.max(0.1))
            .clamping(egui::SliderClamping::Edits)
            .suffix(" px")
            .max_decimals(1);
        ui.add(slider).on_hover_text(tip).changed().then_some(value)
    })
}
