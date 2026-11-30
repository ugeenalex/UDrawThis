//! Инструменты рисования. Каждый инструмент — конечный автомат: получает события
//! ввода в координатах документа и возвращает команды, сам документ не меняет.
//! Поэтому инструменты тестируются без окна, подачей последовательности событий.

mod pencil;
mod shape;

use kurbo::Point;
use ud_model::{Command, Document, NodeId, Rgba};
use ud_scene::DrawOp;

pub use pencil::PencilTool;
pub use shape::{ShapeKind, ShapeTool};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PointerPhase {
    Press,
    Move,
    Release,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Modifiers {
    pub shift: bool,
    pub alt: bool,
}

/// Нормализованное событие указателя.
#[derive(Debug, Clone, Copy)]
pub struct PointerEvent {
    pub phase: PointerPhase,
    /// Позиция в координатах документа.
    pub pos: Point,
    /// Давление 0..=1; мышь даёт 1.
    pub pressure: f32,
    /// Время события, секунды.
    pub time: f64,
    pub modifiers: Modifiers,
}

/// Текущие настройки рисования из панели инструментов.
#[derive(Debug, Clone, Copy)]
pub struct ToolStyle {
    pub fill: Rgba,
    pub stroke: Rgba,
    pub stroke_width: f64,
    /// Сглаживание карандаша: допуск аппроксимации в пикселях экрана.
    pub smoothing: f64,
}

impl Default for ToolStyle {
    fn default() -> Self {
        Self {
            fill: Rgba::new(0.30, 0.55, 0.90, 1.0),
            stroke: Rgba::BLACK,
            stroke_width: 3.0,
            smoothing: 1.5,
        }
    }
}

pub struct ToolCtx<'a> {
    pub doc: &'a Document,
    /// Контейнер, куда инструмент добавляет новые фигуры.
    pub target: Option<NodeId>,
    pub style: &'a ToolStyle,
    /// Текущий зум вьюпорта: точность аппроксимации зависит от него.
    pub zoom: f64,
}

pub trait Tool {
    fn name(&self) -> &'static str;
    fn on_event(&mut self, event: &PointerEvent, ctx: &ToolCtx<'_>) -> Vec<Box<dyn Command>>;
    /// Временная отрисовка поверх документа, пока идёт жест.
    fn overlay(&self, ctx: &ToolCtx<'_>) -> Vec<DrawOp>;
    fn cancel(&mut self);
}
