use crate::InputEvent;
use kurbo::{BezPath, Point};
use ud_model::{Command, Document, NodeId, Style};

/// Контекст, который приложение передаёт инструменту на каждое событие.
#[derive(Clone, Copy, Debug)]
pub struct ToolCtx<'a> {
    pub doc: &'a Document,
    /// Активный слой, куда добавляются фигуры.
    pub layer: Option<NodeId>,
    /// Стиль новых фигур.
    pub style: Style,
    /// Масштаб вида: экранных пикселей на единицу документа.
    pub zoom: f64,
    /// Сглаживание карандаша 0..=1.
    pub smoothing: f64,
}

impl ToolCtx<'_> {
    /// Перевод экранных пикселей в единицы документа.
    #[must_use]
    pub fn screen_px(&self, px: f64) -> f64 {
        px / self.zoom.max(1e-6)
    }
}

/// Результат обработки события.
#[derive(Debug, Default)]
pub struct ToolOutput {
    pub commands: Vec<Box<dyn Command>>,
    /// Сообщение для строки состояния.
    pub status: Option<String>,
}

impl ToolOutput {
    #[must_use]
    pub fn command(cmd: impl Command + 'static) -> Self {
        Self { commands: vec![Box::new(cmd)], status: None }
    }

    #[must_use]
    pub fn status(text: impl Into<String>) -> Self {
        Self { commands: Vec::new(), status: Some(text.into()) }
    }
}

/// Маркер узла или ручки в оверлее.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum OverlayHandle {
    Node { pos: Point, highlighted: bool },
    Handle { anchor: Point, pos: Point },
}

/// Временная графика поверх холста, в координатах документа.
#[derive(Clone, Debug, Default)]
pub struct Overlay {
    /// Превью будущей фигуры в её стиле.
    pub preview: Option<(BezPath, Style)>,
    /// Тонкие вспомогательные линии (резинка до курсора).
    pub guides: Vec<BezPath>,
    pub handles: Vec<OverlayHandle>,
}

pub trait Tool {
    fn name(&self) -> &'static str;
    /// Подсказка в строке состояния.
    fn hint(&self) -> &'static str;
    fn on_event(&mut self, ev: &InputEvent, ctx: &ToolCtx<'_>) -> ToolOutput;
    fn overlay(&self, ctx: &ToolCtx<'_>) -> Overlay;
    /// Завершить незаконченное построение (смена инструмента, сохранение).
    fn finish(&mut self, ctx: &ToolCtx<'_>) -> ToolOutput;
    /// Сбросить построение без результата.
    fn cancel(&mut self);
    /// Идёт ли построение (инструмент перехватывает Enter/Escape).
    fn is_active(&self) -> bool;
}
