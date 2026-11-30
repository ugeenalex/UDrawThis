use crate::{BrushId, Rgba};
use serde::{Deserialize, Serialize};

/// Краска. Градиенты и текстуры добавятся на этапе «Заливки и структура».
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub enum Paint {
    Solid(Rgba),
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum FillRule {
    #[default]
    NonZero,
    EvenOdd,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum LineCap {
    Butt,
    #[default]
    Round,
    Square,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum LineJoin {
    Miter,
    #[default]
    Round,
    Bevel,
}

/// Обводка: простая или кистью по контуру (`brush`).
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct StrokeStyle {
    pub paint: Paint,
    pub width: f64,
    pub cap: LineCap,
    pub join: LineJoin,
    /// Кисть документа; `None` — простая обводка.
    #[serde(default)]
    pub brush: Option<BrushId>,
}

impl Default for StrokeStyle {
    fn default() -> Self {
        Self { paint: Paint::Solid(Rgba::BLACK), width: 3.0, cap: LineCap::Round, join: LineJoin::Round, brush: None }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Style {
    pub fill: Option<Paint>,
    pub fill_rule: FillRule,
    pub stroke: Option<StrokeStyle>,
}

impl Default for Style {
    fn default() -> Self {
        Self { fill: None, fill_rule: FillRule::NonZero, stroke: Some(StrokeStyle::default()) }
    }
}
