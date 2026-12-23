use ud_model::{BrushId, Document, LineCap, LineJoin, Paint, Rgba, StrokeAlign, StrokeStyle, Style};
use ud_tools::ShapeParams;

/// Параметры новых фигур из панели «Инструмент».
#[derive(Clone, Copy, Debug)]
pub struct ToolSettings {
    pub stroke_enabled: bool,
    pub stroke_color: [f32; 4],
    pub stroke_width: f64,
    pub stroke_align: StrokeAlign,
    pub fill_enabled: bool,
    pub fill_color: [f32; 4],
    pub smoothing: f64,
    /// Нажим пера меняет ширину штриха карандаша.
    pub pressure: bool,
    /// Замок у «Размера» в «Трансформации»: размер меняется пропорционально, и полями, и ручками рамки.
    pub size_lock: bool,
    /// Кисть обводки; `None` — простая обводка.
    pub brush: Option<BrushId>,
    /// Новые многоугольники и звёзды (инструмент «Треугольник»).
    pub polygon: ShapeParams,
    /// Скругление углов новых прямоугольников.
    pub rect_corner: f64,
    /// Относительно чего выравнивать выделение.
    pub align_to: ud_tools::align::AlignTo,
}

impl Default for ToolSettings {
    fn default() -> Self {
        Self {
            stroke_enabled: true,
            stroke_color: [0.1, 0.1, 0.12, 1.0],
            stroke_width: 4.0,
            stroke_align: StrokeAlign::default(),
            fill_enabled: false,
            fill_color: [0.95, 0.55, 0.25, 1.0],
            smoothing: 0.5,
            pressure: true,
            size_lock: false,
            brush: None,
            polygon: ShapeParams::default(),
            rect_corner: 0.0,
            align_to: ud_tools::align::AlignTo::default(),
        }
    }
}

impl ToolSettings {
    /// Параметры новых примитивов для инструмента: у прямоугольника — своё скругление.
    #[must_use]
    pub fn shape_params(&self, rectangle: bool) -> ShapeParams {
        if rectangle { ShapeParams { corner: self.rect_corner, ..self.polygon } } else { self.polygon }
    }

    /// Стиль новых фигур; кисть, которой уже нет в документе, не используется.
    #[must_use]
    pub fn style(&self, doc: &Document) -> Style {
        let rgba = |[r, g, b, a]: [f32; 4]| Paint::Solid(Rgba::new(r, g, b, a));
        Style {
            fill: self.fill_enabled.then(|| rgba(self.fill_color)),
            stroke: self.stroke_enabled.then(|| StrokeStyle {
                paint: rgba(self.stroke_color),
                width: self.stroke_width,
                cap: LineCap::Round,
                join: LineJoin::Round,
                brush: self.brush.filter(|&id| doc.brush(id).is_some()),
                align: self.stroke_align,
            }),
            ..Style::default()
        }
    }
}
