//! Секция «Фигура» в «Свойствах»: число углов и сведение к центру у многоугольника,
//! скругление углов у прямоугольника и многоугольника. Правит выделенную фигуру,
//! а без неё — параметры новых фигур активного инструмента.

use crate::app::UDrawApp;
use crate::i18n::{tf, tr};
use crate::toolbox::ToolKind;
use crate::widgets;
use eframe::egui;
use ud_model::command::SetGeometry;
use ud_model::{Geometry, MAX_PINCH, MAX_SIDES, NodeId, Primitive};

/// Наибольший радиус в поле параметров новых фигур: размер фигуры ещё неизвестен.
const MAX_NEW_RADIUS: f64 = 1000.0;

/// Правки, общие для выделенной фигуры и параметров новых.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct ShapeEdit {
    sides: Option<u8>,
    pinch: Option<f64>,
    radius: Option<f64>,
}

impl ShapeEdit {
    const fn is_empty(&self) -> bool {
        self.sides.is_none() && self.pinch.is_none() && self.radius.is_none()
    }
}

pub fn section(app: &mut UDrawApp, ui: &mut egui::Ui) {
    if let Some((id, prim)) = selected_primitive(app) {
        widgets::section(ui, "shape", tr("Фигура"), |_| {}, |ui| selected(app, ui, id, &prim));
        return;
    }
    let kind = app.tools.kind();
    if matches!(kind, ToolKind::Rectangle | ToolKind::Triangle) {
        widgets::section(ui, "shape", tr("Фигура"), |_| {}, |ui| defaults(app, ui, kind));
    }
}

/// Единственная выделенная редактируемая фигура-примитив с углами.
fn selected_primitive(app: &UDrawApp) -> Option<(NodeId, Primitive)> {
    let &[id] = app.selection.as_slice() else { return None };
    let Some((Geometry::Primitive(prim), _)) = app.doc.doc.shape(id) else { return None };
    (prim.corner_count() > 0 && app.doc.doc.is_editable(id)).then(|| (id, prim.clone()))
}

fn selected(app: &mut UDrawApp, ui: &mut egui::Ui, id: NodeId, prim: &Primitive) {
    let corner = app.active_corner();
    let mut edit = ShapeEdit::default();
    if let Primitive::Polygon { sides, pinch, .. } = *prim {
        polygon_rows(ui, sides, pinch, &mut edit);
    }
    let max = prim.max_corner_radius(corner);
    let radius = corner.map_or_else(|| prim.corner_radius(0), |i| prim.corner_radius(i));
    let mut target = corner;
    radius_row(ui, radius, max, Some((&mut target, prim.corner_count())), &mut edit);
    if target != corner {
        app.corner = target.map(|i| (id, i));
    }
    if corner.is_none() && prim.uniform_corner_radius().is_none() {
        widgets::hint(ui, tr("Углы скруглены по-разному"));
    }
    widgets::hint(ui, tr("Кружки в углах фигуры — скругление, щелчок по кружку выделяет угол"));
    if edit.is_empty() {
        return;
    }
    let mut next = prim.clone();
    if let Some(sides) = edit.sides {
        next.set_sides(sides);
    }
    if let Some(pinch) = edit.pinch {
        next.set_pinch(pinch);
    }
    let label = if let Some(radius) = edit.radius {
        next.set_corner_radius(target, radius);
        "скругление"
    } else {
        "параметры фигуры"
    };
    if next != *prim {
        app.execute_ui_edit(vec![Box::new(SetGeometry::labeled(id, Geometry::Primitive(next), label))]);
    }
}

fn defaults(app: &mut UDrawApp, ui: &mut egui::Ui, kind: ToolKind) {
    let mut edit = ShapeEdit::default();
    let rectangle = kind == ToolKind::Rectangle;
    let params = app.settings.shape_params(rectangle);
    if !rectangle {
        polygon_rows(ui, params.sides, params.pinch, &mut edit);
    }
    radius_row(ui, params.corner, MAX_NEW_RADIUS, None, &mut edit);
    widgets::hint(ui, tr("Параметры новых фигур"));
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

/// «Углы» и «Свести в центр».
fn polygon_rows(ui: &mut egui::Ui, sides: u8, pinch: f64, edit: &mut ShapeEdit) {
    widgets::prop_row(ui, tr("Углы"), |ui| {
        let mut value = sides;
        let response = ui.add(widgets::value_field(&mut value, 3..=MAX_SIDES).speed(0.1));
        if response.on_hover_text(tr("Число углов многоугольника")).changed() {
            edit.sides = Some(value);
        }
    });
    widgets::prop_row(ui, tr("Свести в центр"), |ui| {
        let mut percent = pinch * 100.0;
        let slider = egui::Slider::new(&mut percent, 0.0..=MAX_PINCH * 100.0)
            .clamping(egui::SliderClamping::Edits)
            .suffix(" %")
            .fixed_decimals(0);
        if ui.add(slider).on_hover_text(tr("Больше нуля — звезда: впадины между углами сводятся к центру")).changed()
        {
            edit.pinch = Some(percent / 100.0);
        }
    });
}

/// «Скругление»: радиус и, у выделенной фигуры, выбор угла (`None` — все углы).
fn radius_row(
    ui: &mut egui::Ui,
    radius: f64,
    max: f64,
    target: Option<(&mut Option<usize>, usize)>,
    edit: &mut ShapeEdit,
) {
    widgets::prop_row(ui, tr("Скругление"), |ui| {
        let mut value = radius;
        let field = widgets::value_field(&mut value, 0.0..=max.max(0.0)).suffix(" px").max_decimals(1).speed(0.25);
        if ui.add(field).changed() {
            edit.radius = Some(value);
        }
        let Some((target, count)) = target else { return };
        let label = |t: Option<usize>| t.map_or_else(|| tr("Все углы").to_owned(), |i| tf("Угол {}", &[&(i + 1)]));
        egui::ComboBox::from_id_salt("corner-target")
            .selected_text(label(*target))
            .show_ui(ui, |ui| {
                ui.selectable_value(target, None, label(None));
                for i in 0..count {
                    ui.selectable_value(target, Some(i), label(Some(i)));
                }
            })
            .response
            .on_hover_text(tr("Какие углы скруглять"));
    });
}
