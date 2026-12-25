//! Оформление (заливка, обводка, толщина) выделенных фигур или новых фигур.
//! Одна точка правки для панели «Свойства», квадратов цвета и образцов.

use crate::app::UDrawApp;
use ud_model::command::{SetNodeProps, SetStyle};
use ud_model::{Command, Document, NodeId, NodeProps, Paint, Rgba, StrokeAlign, StrokeStyle, Style, Texture};

/// Какой цвет правят квадраты цвета и образцы: заливку или обводку.
pub use ud_model::PaintTarget as ColorTarget;

/// Поля оформления, которые правит интерфейс.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Appearance {
    pub stroke: bool,
    pub stroke_color: [f32; 4],
    pub width: f64,
    pub align: StrokeAlign,
    pub fill: bool,
    pub fill_color: [f32; 4],
}

fn rgba([r, g, b, a]: [f32; 4]) -> Paint {
    Paint::Solid(Rgba::new(r, g, b, a))
}

/// Цвет сплошной краски или текстуры на цвете; у картинки в своих цветах его нет.
fn components(paint: &Paint) -> Option<[f32; 4]> {
    let tint = paint.texture().filter(|t| t.tinted).map(|t| t.color);
    paint.solid().or(tint).map(|c| [c.r, c.g, c.b, c.a])
}

impl Appearance {
    /// Оформление фигуры; выключенные цвета берутся из `fallback`, чтобы включение не давало чёрный.
    fn of(style: &Style, fallback: &Self) -> Self {
        Self {
            stroke: style.stroke.is_some(),
            stroke_color: style.stroke.as_ref().and_then(|s| components(&s.paint)).unwrap_or(fallback.stroke_color),
            width: style.stroke.as_ref().map_or(fallback.width, |s| s.width),
            align: style.stroke.as_ref().map_or(fallback.align, |s| s.align),
            fill: style.fill.is_some(),
            fill_color: style.fill.as_ref().and_then(components).unwrap_or(fallback.fill_color),
        }
    }

    /// Цвет цели; `None` — цель выключена («без цвета»).
    #[must_use]
    pub const fn color(&self, target: ColorTarget) -> Option<[f32; 4]> {
        match target {
            ColorTarget::Fill if self.fill => Some(self.fill_color),
            ColorTarget::Stroke if self.stroke => Some(self.stroke_color),
            _ => None,
        }
    }

    /// Цвет цели, даже если она выключена (для диалога выбора цвета).
    #[must_use]
    pub const fn raw_color(&self, target: ColorTarget) -> [f32; 4] {
        match target {
            ColorTarget::Fill => self.fill_color,
            ColorTarget::Stroke => self.stroke_color,
        }
    }

    /// Задаёт цвет цели; `None` выключает её.
    pub fn set_color(&mut self, target: ColorTarget, color: Option<[f32; 4]>) {
        let (enabled, slot) = match target {
            ColorTarget::Fill => (&mut self.fill, &mut self.fill_color),
            ColorTarget::Stroke => (&mut self.stroke, &mut self.stroke_color),
        };
        *enabled = color.is_some();
        if let Some(c) = color {
            *slot = c;
        }
    }

    /// Меняет местами заливку и обводку (Shift+X).
    pub fn swap(&mut self) {
        std::mem::swap(&mut self.fill, &mut self.stroke);
        std::mem::swap(&mut self.fill_color, &mut self.stroke_color);
    }

    /// Переносит на стиль только поля, изменённые относительно `before`.
    /// Выбранный цвет красит текстуру на цвете, а картинку в своих цветах заменяет.
    fn apply_diff(&self, before: &Self, style: &mut Style, template: &StrokeStyle) {
        if self.fill != before.fill || self.fill_color != before.fill_color {
            style.fill = self.fill.then(|| match style.fill.as_ref().and_then(Paint::texture).filter(|t| t.tinted) {
                Some(t) => {
                    let [r, g, b, a] = self.fill_color;
                    Paint::Texture(Texture { color: Rgba::new(r, g, b, a), ..t })
                }
                None => rgba(self.fill_color),
            });
        }
        if self.stroke != before.stroke {
            let base = style.stroke.take().unwrap_or_else(|| template.clone());
            style.stroke = self.stroke.then(|| StrokeStyle {
                paint: rgba(self.stroke_color),
                width: self.width,
                align: self.align,
                ..base
            });
        }
        if let Some(stroke) = &mut style.stroke {
            if self.stroke_color != before.stroke_color {
                stroke.paint = rgba(self.stroke_color);
            }
            if (self.width - before.width).abs() > f64::EPSILON {
                stroke.width = self.width;
            }
            if self.align != before.align {
                stroke.align = self.align;
            }
        }
    }
}

/// Оформление новых фигур из настроек инструмента.
fn defaults(app: &UDrawApp) -> Appearance {
    let s = &app.settings;
    Appearance {
        stroke: s.stroke_enabled,
        stroke_color: s.stroke_color,
        width: s.stroke_width,
        align: s.stroke_align,
        fill: s.fill_enabled,
        fill_color: s.fill_color,
    }
}

/// Что показывать: оформление первой выделенной фигуры, без выделения — новых фигур.
#[must_use]
pub fn current(app: &UDrawApp) -> Appearance {
    let defaults = defaults(app);
    app.selected_shapes()
        .first()
        .and_then(|&id| app.doc.doc.shape(id))
        .map_or(defaults, |(_, style)| Appearance::of(style, &defaults))
}

/// Общая непрозрачность выделения — первого объекта; группа берётся целиком.
/// `None` — править нечего.
#[must_use]
pub fn opacity(app: &UDrawApp) -> Option<f32> {
    let doc = &app.doc.doc;
    app.selection.iter().find(|&&id| doc.is_editable(id)).and_then(|&id| doc.node(id)).map(|n| n.opacity)
}

/// Задаёт общую непрозрачность выделенным объектам; жест — один шаг истории.
pub fn set_opacity(app: &mut UDrawApp, opacity: f32) {
    let doc = &app.doc.doc;
    let editable = app.selection.iter().filter(|&&id| doc.is_editable(id));
    let commands: Vec<_> = editable.filter_map(|&id| opacity_command(doc, id, opacity)).collect();
    if !commands.is_empty() {
        app.execute_ui_edit(commands);
    }
}

pub fn opacity_command(doc: &Document, id: NodeId, opacity: f32) -> Option<Box<dyn Command>> {
    let props = NodeProps { opacity, ..doc.node(id)?.props() };
    Some(Box::new(SetNodeProps::new(id, props)))
}

/// Есть ли у обводки стороны: хоть один выделенный контур замкнут.
/// Без выделения — для новых фигур.
#[must_use]
pub fn alignable(app: &UDrawApp) -> bool {
    let doc = &app.doc.doc;
    let shapes = app.selected_shapes();
    shapes.is_empty()
        || shapes.iter().filter_map(|&id| doc.shape(id)).any(|(geometry, _)| {
            let probe = StrokeStyle { align: StrokeAlign::Inside, ..StrokeStyle::default() };
            probe.align_on(&geometry.to_bezpath()) == StrokeAlign::Inside
        })
}

/// Как записать правку в историю.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EditKind {
    /// Отдельный шаг (клик по образцу, «OK» в диалоге).
    Step,
    /// Часть жеста (ползунок): один шаг до отпускания.
    Gesture,
}

/// Применяет правку `edit` (относительно `before`) к выделенным фигурам и делает
/// её оформлением новых фигур, как в Illustrator.
pub fn apply(app: &mut UDrawApp, before: &Appearance, edit: &Appearance, kind: EditKind) {
    if edit == before {
        return;
    }
    let s = &mut app.settings;
    s.stroke_enabled = edit.stroke;
    s.stroke_color = edit.stroke_color;
    s.stroke_width = edit.width;
    s.stroke_align = edit.align;
    s.fill_enabled = edit.fill;
    s.fill_color = edit.fill_color;
    let template = app.settings.style(&app.doc.doc).stroke.unwrap_or_default();
    let commands: Vec<Box<dyn Command>> = app
        .selected_shapes()
        .into_iter()
        .filter(|&id| app.doc.doc.is_editable(id))
        .filter_map(|id| {
            let mut style = app.doc.doc.shape(id)?.1.clone();
            edit.apply_diff(before, &mut style, &template);
            Some(Box::new(SetStyle::new(id, style)) as Box<dyn Command>)
        })
        .collect();
    if commands.is_empty() {
        return;
    }
    match kind {
        EditKind::Step => app.execute_all(commands, None),
        EditKind::Gesture => app.execute_ui_edit(commands),
    }
}

/// Задаёт цвет цели одним шагом истории.
pub fn set_target_color(app: &mut UDrawApp, target: ColorTarget, color: Option<[f32; 4]>) {
    let before = current(app);
    let mut edit = before;
    edit.set_color(target, color);
    apply(app, &before, &edit, EditKind::Step);
}
