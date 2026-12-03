//! Трансформация выделения: габариты, ручки рамки и готовые команды.

use kurbo::{Affine, Point, Rect, Shape, Vec2};
use ud_model::command::SetGeometries;
use ud_model::{Document, Geometry, NodeId, Style};

/// Ручка рамки: направление от центра по осям, каждая компонента −1, 0 или 1.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HandleDir {
    pub x: i8,
    pub y: i8,
}

impl HandleDir {
    /// Восемь ручек: углы и середины сторон.
    pub const ALL: [Self; 8] = [
        Self { x: -1, y: -1 },
        Self { x: 0, y: -1 },
        Self { x: 1, y: -1 },
        Self { x: 1, y: 0 },
        Self { x: 1, y: 1 },
        Self { x: 0, y: 1 },
        Self { x: -1, y: 1 },
        Self { x: -1, y: 0 },
    ];

    #[must_use]
    pub const fn is_corner(self) -> bool {
        self.x != 0 && self.y != 0
    }

    /// Точка ручки на рамке.
    #[must_use]
    pub fn point(self, bounds: Rect) -> Point {
        let pick = |dir: i8, lo: f64, hi: f64| match dir {
            -1 => lo,
            1 => hi,
            _ => (lo + hi) / 2.0,
        };
        Point::new(pick(self.x, bounds.x0, bounds.x1), pick(self.y, bounds.y0, bounds.y1))
    }

    /// Противоположная ручка — неподвижная точка масштаба.
    #[must_use]
    pub const fn opposite(self) -> Self {
        Self { x: -self.x, y: -self.y }
    }
}

/// Габариты геометрии редактируемых фигур выделения (без толщины обводки);
/// группы раскрываются в свои фигуры.
#[must_use]
pub fn selection_bounds(doc: &Document, ids: &[NodeId]) -> Option<Rect> {
    doc.expand_shapes(ids)
        .iter()
        .filter(|&&id| doc.is_editable(id))
        .filter_map(|&id| doc.shape(id).map(|(g, _)| g.to_bezpath().bounding_box()))
        .reduce(|a, b| a.union(b))
}

/// Снимок фигуры для трансформации: геометрия и стиль (текстуры едут с фигурой).
pub type ShapeSnapshot = (NodeId, Geometry, Style);

/// Исходное состояние редактируемых фигур: от него считается каждый шаг жеста.
#[must_use]
pub fn snapshot(doc: &Document, ids: &[NodeId]) -> Vec<ShapeSnapshot> {
    doc.expand_shapes(ids)
        .iter()
        .filter(|&&id| doc.is_editable(id))
        .filter_map(|&id| doc.shape(id).map(|(g, s)| (id, g.clone(), s.clone())))
        .collect()
}

/// Команда, которая переводит снимок в преобразованное состояние.
#[must_use]
pub fn transform_snapshot(label: &'static str, items: &[ShapeSnapshot], a: Affine) -> Option<SetGeometries> {
    (!items.is_empty()).then(|| {
        SetGeometries::new(
            label,
            items.iter().map(|(id, g, s)| (*id, g.transformed(a), s.clone().transformed(a))).collect(),
        )
    })
}

/// Преобразование выделения вокруг центра его габаритов (поворот, отражение из меню).
#[must_use]
pub fn transform_about_center(doc: &Document, ids: &[NodeId], label: &'static str, a: Affine) -> Option<SetGeometries> {
    let center = selection_bounds(doc, ids)?.center().to_vec2();
    transform_snapshot(label, &snapshot(doc, ids), about(center, a))
}

/// `a`, применённое вокруг точки `center`.
#[must_use]
pub fn about(center: Vec2, a: Affine) -> Affine {
    Affine::translate(center) * a * Affine::translate(-center)
}

/// Масштаб, который переводит рамку `from` в рамку `to`, левый верхний угол в левый верхний.
#[must_use]
pub fn fit_rect(from: Rect, to: Rect) -> Affine {
    let sx = if from.width().abs() > 1e-9 { to.width() / from.width() } else { 1.0 };
    let sy = if from.height().abs() > 1e-9 { to.height() / from.height() } else { 1.0 };
    Affine::translate(to.origin().to_vec2())
        * Affine::scale_non_uniform(sx, sy)
        * Affine::translate(-from.origin().to_vec2())
}
