use crate::{BrushId, ImageId, Rgba};
use kurbo::{Affine, BezPath, PathEl, Point, Rect, Vec2};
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

    /// Опорные точки для градиента из краски: у градиента — его же, у цвета —
    /// от этого цвета к нему же прозрачному (без краски — от `fallback`).
    #[must_use]
    pub fn seed_stops(paint: Option<&Paint>, fallback: Rgba) -> Vec<GradientStop> {
        if let Some(g) = paint.and_then(Paint::gradient) {
            return g.stops.clone();
        }
        let color = paint.and_then(Paint::solid).unwrap_or(fallback);
        Self::two_stops(color, color.with_alpha_factor(0.0))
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

    /// Доля оси 0..=1, где на ней показывается опорная точка `offset`:
    /// у цилиндра точки задают первую половину оси, вторая — отражение.
    #[must_use]
    pub fn axis_t(&self, offset: f32) -> f64 {
        let t = f64::from(offset);
        if self.kind == GradientKind::Cylinder { t / 2.0 } else { t }
    }

    /// Обратное к [`Self::axis_t`]: положение опорной точки по доле оси.
    #[must_use]
    #[allow(clippy::cast_possible_truncation)]
    pub fn offset_at_axis(&self, t: f64) -> f32 {
        let t = if self.kind == GradientKind::Cylinder { t * 2.0 } else { t };
        t.clamp(0.0, 1.0) as f32
    }

    /// Точка на оси в доле `t`.
    #[must_use]
    pub fn axis_point(&self, t: f64) -> Point {
        self.start.lerp(self.end, t)
    }

    /// Проекция точки на ось: доля оси без ограничения 0..=1.
    #[must_use]
    pub fn project(&self, pos: Point) -> f64 {
        let axis = self.end - self.start;
        let len2 = axis.hypot2();
        if len2 < 1e-12 { 0.0 } else { (pos - self.start).dot(axis) / len2 }
    }

    /// Вставляет точку с цветом градиента в этом месте; возвращает её индекс.
    pub fn insert_stop(&mut self, offset: f32) -> usize {
        self.sort_stops();
        // Цвет берётся вдоль заданных точек, без отражения цилиндра.
        let plain = Self { kind: GradientKind::Linear, ..self.clone() };
        let color = plain.color_at(offset);
        let index = self.stops.iter().position(|s| s.offset > offset).unwrap_or(self.stops.len());
        self.stops.insert(index, GradientStop { offset, color });
        index
    }

    /// Двигает точку `index` в `offset`; возвращает её новый индекс после сортировки.
    pub fn move_stop(&mut self, index: usize, offset: f32) -> usize {
        let Some(stop) = self.stops.get_mut(index) else { return index };
        stop.offset = offset.clamp(0.0, 1.0);
        let moved = *stop;
        self.sort_stops();
        // Совпадающие положения: ищем ту же точку по значению, начиная с прежнего места.
        self.stops.iter().position(|s| *s == moved).unwrap_or(index)
    }

    /// Убирает точку, если после этого их останется хотя бы две.
    pub fn remove_stop(&mut self, index: usize) -> bool {
        if self.stops.len() <= 2 || index >= self.stops.len() {
            return false;
        }
        self.stops.remove(index);
        true
    }

    /// Точки в обратном порядке: цвета меняются местами вдоль оси.
    #[must_use]
    pub fn reversed(mut self) -> Self {
        for stop in &mut self.stops {
            stop.offset = 1.0 - stop.offset;
        }
        self.stops.reverse();
        self
    }

    fn sort_stops(&mut self) {
        self.stops.sort_by(|a, b| a.offset.total_cmp(&b.offset));
    }

    /// Длина оси.
    #[must_use]
    pub fn length(&self) -> f64 {
        self.start.distance(self.end)
    }

    /// Та же ось с новой длиной: линейный растягивается от середины, радиальный — от центра.
    #[must_use]
    pub fn with_length(self, length: f64) -> Self {
        let axis = self.end - self.start;
        let old = axis.hypot();
        if old < 1e-9 {
            return self;
        }
        let k = length.max(1e-3) / old;
        if self.kind == GradientKind::Radial {
            return Self { end: self.start + axis * k, ..self };
        }
        let mid = self.start.midpoint(self.end);
        Self { start: mid - axis * (k / 2.0), end: mid + axis * (k / 2.0), ..self }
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
    /// Рисунок картинки ложится светотенью на цвет `color`, а свои цвета не показывает.
    #[serde(default)]
    pub tinted: bool,
    #[serde(default = "Texture::default_color")]
    pub color: Rgba,
    /// Насколько рисунок виден на цвете, 0..=1.
    #[serde(default = "Texture::default_strength")]
    pub strength: f32,
}

impl Texture {
    const fn default_color() -> Rgba {
        Rgba::new(0.6, 0.6, 0.6, 1.0)
    }

    const fn default_strength() -> f32 {
        0.5
    }

    /// Текстура с левым верхним углом картинки в `origin` и масштабом `scale`.
    #[must_use]
    pub fn at(image: ImageId, origin: Point, scale: f64) -> Self {
        Self {
            image,
            transform: Affine::translate(origin.to_vec2()) * Affine::scale(scale),
            opacity: 1.0,
            tinted: false,
            color: Self::default_color(),
            strength: Self::default_strength(),
        }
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

/// Где лежит обводка относительно контура фигуры. У незамкнутых контуров
/// внутренней стороны нет — они всегда рисуются посередине.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum StrokeAlign {
    Outside,
    #[default]
    Center,
    Inside,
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
    #[serde(default)]
    pub align: StrokeAlign,
}

impl StrokeStyle {
    /// Положение, с которым обводка контура `path` рисуется на самом деле.
    #[must_use]
    pub fn align_on(&self, path: &BezPath) -> StrokeAlign {
        if self.align == StrokeAlign::Center || is_closed(path) { self.align } else { StrokeAlign::Center }
    }

    /// На сколько обводка контура `path` выходит внутрь и наружу.
    #[must_use]
    pub fn reach(&self, path: &BezPath) -> (f64, f64) {
        match self.align_on(path) {
            StrokeAlign::Outside => (0.0, self.width),
            StrokeAlign::Center => (self.width * 0.5, self.width * 0.5),
            StrokeAlign::Inside => (self.width, 0.0),
        }
    }
}

/// Замкнуты ли все подпути: явно или совпавшими концами (так приходит эллипс).
fn is_closed(path: &BezPath) -> bool {
    const EPS: f64 = 1e-6;
    let els = path.elements();
    let mut start = Point::ZERO;
    !els.is_empty()
        && els.iter().enumerate().all(|(i, el)| {
            if let PathEl::MoveTo(p) = el {
                start = *p;
            }
            let last = els.get(i + 1).is_none_or(|next| matches!(next, PathEl::MoveTo(_)));
            !last
                || match el {
                    PathEl::ClosePath => true,
                    PathEl::MoveTo(_) => false,
                    PathEl::LineTo(p) | PathEl::QuadTo(_, p) | PathEl::CurveTo(_, _, p) => p.distance(start) < EPS,
                }
        })
}

impl Default for StrokeStyle {
    fn default() -> Self {
        Self {
            paint: Paint::Solid(Rgba::BLACK),
            width: 3.0,
            cap: LineCap::Round,
            join: LineJoin::Round,
            brush: None,
            align: StrokeAlign::Center,
        }
    }
}

/// Какая краска фигуры имеется в виду: заливка или краска обводки.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PaintTarget {
    #[default]
    Fill,
    Stroke,
}

impl PaintTarget {
    #[must_use]
    pub const fn other(self) -> Self {
        match self {
            Self::Fill => Self::Stroke,
            Self::Stroke => Self::Fill,
        }
    }

    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Fill => "Заливка",
            Self::Stroke => "Обводка",
        }
    }

    /// Краска цели у стиля.
    #[must_use]
    pub fn paint(self, style: &Style) -> Option<&Paint> {
        match self {
            Self::Fill => style.fill.as_ref(),
            Self::Stroke => style.stroke.as_ref().map(|s| &s.paint),
        }
    }

    /// Изменяемая краска цели; у фигуры без обводки её нет.
    pub fn paint_mut(self, style: &mut Style) -> Option<&mut Paint> {
        match self {
            Self::Fill => style.fill.as_mut(),
            Self::Stroke => style.stroke.as_mut().map(|s| &mut s.paint),
        }
    }

    /// Градиент цели, если краска — градиент.
    #[must_use]
    pub fn gradient(self, style: &Style) -> Option<&Gradient> {
        self.paint(style)?.gradient()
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

    /// Кисть обводки, если обводка рисуется кистью.
    #[must_use]
    pub fn brush(&self) -> Option<BrushId> {
        self.stroke.as_ref().and_then(|s| s.brush)
    }

    /// Стиль со ссылками на кисть и картинки другого документа (перенос копированием).
    #[must_use]
    pub fn remapped(mut self, brush: impl Fn(BrushId) -> Option<BrushId>, image: impl Fn(ImageId) -> ImageId) -> Self {
        let remap = |paint: &mut Paint| {
            if let Paint::Texture(t) = paint {
                t.image = image(t.image);
            }
        };
        if let Some(fill) = &mut self.fill {
            remap(fill);
        }
        if let Some(stroke) = &mut self.stroke {
            remap(&mut stroke.paint);
            stroke.brush = stroke.brush.and_then(&brush);
        }
        self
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

#[cfg(test)]
mod tests {
    use super::*;

    fn gradient(kind: GradientKind) -> Gradient {
        Gradient {
            kind,
            stops: Gradient::two_stops(Rgba::BLACK, Rgba::WHITE),
            start: Point::new(0.0, 0.0),
            end: Point::new(100.0, 0.0),
        }
    }

    #[test]
    fn stops_insert_move_remove_keep_order() {
        let mut g = gradient(GradientKind::Linear);
        let i = g.insert_stop(0.5);
        assert_eq!(i, 1);
        assert!((g.stops[1].color.r - 0.5).abs() < 1e-6);
        // Точка проходит через соседнюю и меняет индекс.
        assert_eq!(g.move_stop(0, 0.75), 1);
        assert_eq!(g.move_stop(1, 0.1), 0);
        assert!(g.stops.windows(2).all(|w| w[0].offset <= w[1].offset));
        assert!(g.remove_stop(0));
        assert!(!g.remove_stop(0), "меньше двух точек не бывает");
    }

    #[test]
    fn axis_mapping_respects_cylinder_and_projection() {
        let g = gradient(GradientKind::Cylinder);
        assert!((g.axis_t(1.0) - 0.5).abs() < 1e-9);
        assert!((g.offset_at_axis(0.25) - 0.5).abs() < 1e-6);
        assert!((g.project(Point::new(25.0, 40.0)) - 0.25).abs() < 1e-9);
        let long = gradient(GradientKind::Linear).with_length(200.0);
        assert_eq!((long.start.x, long.end.x), (-50.0, 150.0));
        let r = gradient(GradientKind::Linear).reversed();
        assert_eq!(r.stops[0].color, Rgba::WHITE);
    }
}
