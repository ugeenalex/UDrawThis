use crate::{BrushId, ImageId, Rgba};
use kurbo::{Affine, Point, Vec2};
use serde::{Deserialize, Serialize};

/// Краска: сплошной цвет или повторяющаяся текстура.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub enum Paint {
    Solid(Rgba),
    Texture(Texture),
}

impl Paint {
    /// Цвет сплошной краски.
    #[must_use]
    pub const fn solid(self) -> Option<Rgba> {
        match self {
            Self::Solid(c) => Some(c),
            Self::Texture(_) => None,
        }
    }

    #[must_use]
    pub const fn texture(self) -> Option<Texture> {
        match self {
            Self::Texture(t) => Some(t),
            Self::Solid(_) => None,
        }
    }

    /// Краска после преобразования фигуры: текстура едет вместе с ней.
    #[must_use]
    pub fn transformed(self, a: Affine) -> Self {
        match self {
            Self::Solid(_) => self,
            Self::Texture(t) => Self::Texture(Texture { transform: a * t.transform, ..t }),
        }
    }
}

/// Текстура: картинка документа, повторённая по плоскости.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Texture {
    pub image: ImageId,
    /// Пиксели картинки → координаты документа.
    pub transform: Affine,
    /// Непрозрачность 0..=1.
    pub opacity: f32,
}

impl Texture {
    /// Текстура с левым верхним углом картинки в `origin` и масштабом `scale`.
    #[must_use]
    pub fn at(image: ImageId, origin: Point, scale: f64) -> Self {
        Self { image, transform: Affine::translate(origin.to_vec2()) * Affine::scale(scale), opacity: 1.0 }
    }

    /// Средний масштаб (корень из площади преобразования).
    #[must_use]
    pub fn scale(&self) -> f64 {
        self.transform.determinant().abs().sqrt()
    }

    /// Поворот в градусах.
    #[must_use]
    pub fn rotation_deg(&self) -> f64 {
        let [a, b, ..] = self.transform.as_coeffs();
        b.atan2(a).to_degrees()
    }

    /// Те же текстура и сдвиг, но с новыми масштабом и поворотом; точка картинки
    /// под `pivot` остаётся на месте. Перекос, если был, сбрасывается.
    #[must_use]
    pub fn with_scale_rotation(self, scale: f64, rotation_deg: f64, pivot: Point) -> Self {
        let anchor = self.transform.inverse() * pivot;
        let transform = Affine::translate(pivot.to_vec2())
            * Affine::rotate(rotation_deg.to_radians())
            * Affine::scale(scale.max(1e-4))
            * Affine::translate(-anchor.to_vec2());
        Self { transform, ..self }
    }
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

impl Style {
    /// Стиль после преобразования фигуры (текстуры следуют за ней).
    #[must_use]
    pub fn transformed(mut self, a: Affine) -> Self {
        self.fill = self.fill.map(|p| p.transformed(a));
        if let Some(stroke) = &mut self.stroke {
            stroke.paint = stroke.paint.transformed(a);
        }
        self
    }

    #[must_use]
    pub fn translated(self, delta: Vec2) -> Self {
        self.transformed(Affine::translate(delta))
    }

    /// Картинки, на которые ссылаются заливка и обводка.
    pub fn images(&self) -> impl Iterator<Item = ImageId> {
        [self.fill, self.stroke.map(|s| s.paint)].into_iter().flatten().filter_map(|p| p.texture().map(|t| t.image))
    }
}

impl Default for Style {
    fn default() -> Self {
        Self { fill: None, fill_rule: FillRule::NonZero, stroke: Some(StrokeStyle::default()) }
    }
}
