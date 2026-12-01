use crate::{BrushId, ImageId, Rgba};
use kurbo::{Affine, Point, Rect, Vec2};
use serde::{Deserialize, Serialize};

/// Краска: сплошной цвет, повторяющаяся текстура или градиент.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum Paint {
    Solid(Rgba),
    Texture(Texture),
    Gradient(Gradient),
}

impl Paint {
    /// Цвет сплошной краски.
    #[must_use]
    pub const fn solid(&self) -> Option<Rgba> {
        match self {
            Self::Solid(c) => Some(*c),
            Self::Texture(_) | Self::Gradient(_) => None,
        }
    }

    #[must_use]
    pub const fn texture(&self) -> Option<Texture> {
        match self {
            Self::Texture(t) => Some(*t),
            Self::Solid(_) | Self::Gradient(_) => None,
        }
    }

    #[must_use]
    pub const fn gradient(&self) -> Option<&Gradient> {
        match self {
            Self::Gradient(g) => Some(g),
            Self::Solid(_) | Self::Texture(_) => None,
        }
    }

    /// Цвет для образца и пипетки: у градиента — первая точка.
    #[must_use]
    pub fn preview_color(&self) -> Option<Rgba> {
        match self {
            Self::Solid(c) => Some(*c),
            Self::Gradient(g) => g.stops.first().map(|s| s.color),
            Self::Texture(_) => None,
        }
    }

    /// Краска для фигуры с рамкой `bounds`: ось градиента подгоняется под рамку
    /// с прежним углом (новая фигура, заливка инструментом), остальное как есть.
    #[must_use]
    pub fn fitted(self, bounds: Rect) -> Self {
        match self {
            Self::Gradient(g) => {
                let angle = g.angle_deg();
                Self::Gradient(Gradient::fit(g.kind, g.stops, bounds, angle))
            }
            other => other,
        }
    }

    /// Краска после преобразования фигуры: текстура и ось градиента едут вместе с ней.
    #[must_use]
    pub fn transformed(self, a: Affine) -> Self {
        match self {
            Self::Solid(_) => self,
            Self::Texture(t) => Self::Texture(Texture { transform: a * t.transform, ..t }),
            Self::Gradient(g) => Self::Gradient(Gradient { start: a * g.start, end: a * g.end, ..g }),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum GradientKind {
    /// Цвет меняется вдоль оси от начала к концу.
    #[default]
    Linear,
    /// Окружности вокруг начала оси; конец оси лежит на внешней.
    Radial,
    /// Как освещённый цилиндр: от краёв (точка 0) к середине оси (точка 1) и обратно.
    Cylinder,
}

impl GradientKind {
    pub const ALL: [Self; 3] = [Self::Linear, Self::Radial, Self::Cylinder];
}

/// Опорная точка градиента: положение 0..=1 вдоль оси и цвет с прозрачностью.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct GradientStop {
    pub offset: f32,
    pub color: Rgba,
}

/// Градиент с осью в координатах документа: он преобразуется вместе с фигурой.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Gradient {
    pub kind: GradientKind,
    /// Опорные точки по возрастанию `offset`; их минимум две.
    pub stops: Vec<GradientStop>,
    pub start: Point,
    pub end: Point,
}

impl Gradient {
    /// Градиент по рамке фигуры под углом `angle_deg` (0° — слева направо):
    /// линейный и цилиндрический проходят рамку насквозь, радиальный — из центра до угла.
    #[must_use]
    pub fn fit(kind: GradientKind, stops: Vec<GradientStop>, bounds: Rect, angle_deg: f64) -> Self {
        let center = bounds.center();
        let dir = Vec2::from_angle(angle_deg.to_radians());
        let (start, end) = if kind == GradientKind::Radial {
            (center, center + dir * (bounds.width().hypot(bounds.height()) / 2.0))
        } else {
            // Полудлина — проекция рамки на направление: края рамки попадают точно в 0 и 1.
            let half = (bounds.width() * dir.x.abs() + bounds.height() * dir.y.abs()) / 2.0;
            (center - dir * half, center + dir * half)
        };
        Self { kind, stops, start, end }
    }

    /// Две точки: от `a` к `b`.
    #[must_use]
    pub fn two_stops(a: Rgba, b: Rgba) -> Vec<GradientStop> {
        vec![GradientStop { offset: 0.0, color: a }, GradientStop { offset: 1.0, color: b }]
    }

    /// Угол оси в градусах.
    #[must_use]
    pub fn angle_deg(&self) -> f64 {
        (self.end - self.start).angle().to_degrees()
    }

    /// Та же ось с новым углом, повёрнутая вокруг своей середины (у радиального — вокруг центра).
    #[must_use]
    pub fn with_angle(self, angle_deg: f64) -> Self {
        let pivot = if self.kind == GradientKind::Radial { self.start } else { self.start.midpoint(self.end) };
        let rotate = Affine::rotate_about(angle_deg.to_radians() - (self.end - self.start).angle(), pivot);
        Self { start: rotate * self.start, end: rotate * self.end, ..self }
    }

    /// Опорные точки для отрисовки вдоль оси от начала к концу:
    /// у цилиндра точки отражаются от середины оси.
    #[must_use]
    pub fn render_stops(&self) -> Vec<GradientStop> {
        let mut stops = self.stops.clone();
        stops.sort_by(|a, b| a.offset.total_cmp(&b.offset));
        if self.kind != GradientKind::Cylinder {
            return stops;
        }
        let left = stops.iter().map(|s| GradientStop { offset: s.offset / 2.0, ..*s });
        let right = stops.iter().rev().map(|s| GradientStop { offset: 1.0 - s.offset / 2.0, ..*s });
        left.chain(right).collect()
    }

    /// Цвет в точке `t` 0..=1 вдоль оси (для превью полосы в интерфейсе).
    #[must_use]
    pub fn color_at(&self, t: f32) -> Rgba {
        let stops = self.render_stops();
        let Some(first) = stops.first() else { return Rgba::BLACK };
        if t <= first.offset {
            return first.color;
        }
        for pair in stops.windows(2) {
            let (a, b) = (pair[0], pair[1]);
            if t <= b.offset {
                let k = if b.offset > a.offset { (t - a.offset) / (b.offset - a.offset) } else { 1.0 };
                return a.color.lerp(b.color, k);
            }
        }
        stops[stops.len() - 1].color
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
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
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

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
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
            stroke.paint = stroke.paint.clone().transformed(a);
        }
        self
    }

    /// Стиль для фигуры с рамкой `bounds`: градиенты подгоняются под неё.
    #[must_use]
    pub fn fitted(mut self, bounds: Rect) -> Self {
        self.fill = self.fill.map(|p| p.fitted(bounds));
        if let Some(stroke) = &mut self.stroke {
            stroke.paint = stroke.paint.clone().fitted(bounds);
        }
        self
    }

    #[must_use]
    pub fn translated(self, delta: Vec2) -> Self {
        self.transformed(Affine::translate(delta))
    }

    /// Картинки, на которые ссылаются заливка и обводка.
    pub fn images(&self) -> impl Iterator<Item = ImageId> {
        [self.fill.as_ref(), self.stroke.as_ref().map(|s| &s.paint)]
            .into_iter()
            .flatten()
            .filter_map(|p| p.texture().map(|t| t.image))
    }
}

impl Default for Style {
    fn default() -> Self {
        Self { fill: None, fill_rule: FillRule::NonZero, stroke: Some(StrokeStyle::default()) }
    }
}
