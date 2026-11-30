use ud_model::{BrushId, Document, LineCap, LineJoin, Paint, Rgba, StrokeStyle, Style};

/// Параметры новых фигур из панели «Инструмент».
#[derive(Clone, Copy, Debug)]
pub struct ToolSettings {
    pub stroke_enabled: bool,
    pub stroke_color: [f32; 4],
    pub stroke_width: f64,
    pub fill_enabled: bool,
    pub fill_color: [f32; 4],
    pub smoothing: f64,
    /// Кисть обводки; `None` — простая обводка.
    pub brush: Option<BrushId>,
}

impl Default for ToolSettings {
    fn default() -> Self {
        Self {
            stroke_enabled: true,
            stroke_color: [0.1, 0.1, 0.12, 1.0],
            stroke_width: 4.0,
            fill_enabled: false,
            fill_color: [0.95, 0.55, 0.25, 1.0],
            smoothing: 0.5,
            brush: None,
        }
    }
}

impl ToolSettings {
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
            }),
            ..Style::default()
        }
    }
}
