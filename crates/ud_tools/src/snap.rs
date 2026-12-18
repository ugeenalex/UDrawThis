//! Привязка: к направляющим, краям и центру холста и к другим объектам
//! (края и центры их рамок, узлы контуров).
//!
//! Цели собираются один раз на ревизию документа и выделение; допуск зависит
//! от масштаба и задаётся каждый кадр через [`Snapper::set_zoom`].

use crate::hit::geometry_bounds;
use kurbo::{PathEl, Point, Rect, Vec2};
use std::collections::BTreeSet;
use ud_model::{Canvas, Document, Guides, NodeId};

/// Радиус привязки, экранные пиксели.
pub const SNAP_PX: f64 = 7.0;
/// Предел узлов-целей: у длинных штрихов карандаша их тысячи.
const MAX_POINTS: usize = 20_000;

/// Линия или точка, к которой привязались: показывается на холсте.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum SnapLine {
    /// Вертикальная линия с координатой X.
    Vertical(f64),
    /// Горизонтальная линия с координатой Y.
    Horizontal(f64),
    /// Узел или угол рамки другого объекта.
    Point(Point),
}

/// Цели привязки в координатах документа.
#[derive(Clone, Debug, Default)]
pub struct Snapper {
    xs: Vec<f64>,
    ys: Vec<f64>,
    points: Vec<Point>,
    /// Допуск в единицах документа.
    tol: f64,
}

/// Результат привязки по одной оси: сдвиг и координата цели.
type AxisHit = Option<(f64, f64)>;

impl Snapper {
    #[must_use]
    pub fn new(zoom: f64) -> Self {
        let mut s = Self::default();
        s.set_zoom(zoom);
        s
    }

    pub fn set_zoom(&mut self, zoom: f64) {
        self.tol = SNAP_PX / zoom.max(1e-6);
    }

    /// Края и центр холста.
    pub fn add_canvas(&mut self, canvas: &Canvas) {
        let (w, h) = (f64::from(canvas.width), f64::from(canvas.height));
        self.xs.extend([0.0, w / 2.0, w]);
        self.ys.extend([0.0, h / 2.0, h]);
    }

    pub fn add_guides(&mut self, guides: &Guides) {
        self.xs.extend(&guides.vertical);
        self.ys.extend(&guides.horizontal);
    }

    /// Видимые объекты документа, кроме фигур `exclude` (то, что сейчас двигают):
    /// края и центры рамок объектов, их углы и узлы контуров.
    pub fn add_objects(&mut self, doc: &Document, scope: Option<NodeId>, exclude: &[NodeId]) {
        let excluded: BTreeSet<NodeId> = doc.expand_shapes(exclude).into_iter().collect();
        let mut objects = BTreeSet::new();
        for id in crate::hit::shapes_top_down(doc, None) {
            if excluded.contains(&id) || !doc.effective_visibility(id).0 {
                continue;
            }
            objects.insert(doc.object_of(id, scope));
            if self.points.len() < MAX_POINTS
                && let Some((geometry, _)) = doc.shape(id)
            {
                self.points.extend(geometry.to_bezpath().elements().iter().filter_map(|el| match *el {
                    PathEl::MoveTo(p) | PathEl::LineTo(p) | PathEl::QuadTo(_, p) | PathEl::CurveTo(_, _, p) => Some(p),
                    PathEl::ClosePath => None,
                }));
            }
        }
        for id in objects {
            // Объект, часть которого выделена (группа с выделенной фигурой), целью не служит.
            if doc.expand_shapes(&[id]).iter().any(|s| excluded.contains(s)) {
                continue;
            }
            let Some(b) = geometry_bounds(doc, id) else { continue };
            self.xs.extend([b.x0, b.center().x, b.x1]);
            self.ys.extend([b.y0, b.center().y, b.y1]);
            self.points.extend([b.origin(), Point::new(b.x1, b.y0), Point::new(b.x0, b.y1), Point::new(b.x1, b.y1)]);
            self.points.push(b.center());
        }
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.xs.is_empty() && self.ys.is_empty() && self.points.is_empty()
    }

    /// Ближайшая цель для любой из `values`: (сдвиг, координата цели).
    fn best(targets: &[f64], values: &[f64], tol: f64) -> AxisHit {
        let mut best: AxisHit = None;
        for &v in values {
            for &t in targets {
                let d = t - v;
                if d.abs() <= tol && best.is_none_or(|(bd, _)| d.abs() < bd.abs()) {
                    best = Some((d, t));
                }
            }
        }
        best
    }

    /// Точка (узел, угол фигуры), притянутая к ближайшему узлу или углу объекта,
    /// иначе — к линиям по каждой оси отдельно.
    #[must_use]
    pub fn snap_point(&self, p: Point) -> (Point, Vec<SnapLine>) {
        let near = self
            .points
            .iter()
            .copied()
            .filter(|q| q.distance(p) <= self.tol)
            .min_by(|a, b| a.distance(p).total_cmp(&b.distance(p)));
        if let Some(q) = near {
            return (q, vec![SnapLine::Point(q)]);
        }
        let mut out = p;
        let mut lines = Vec::new();
        if let Some((d, x)) = Self::best(&self.xs, &[p.x], self.tol) {
            out.x += d;
            lines.push(SnapLine::Vertical(x));
        }
        if let Some((d, y)) = Self::best(&self.ys, &[p.y], self.tol) {
            out.y += d;
            lines.push(SnapLine::Horizontal(y));
        }
        (out, lines)
    }

    /// Сдвиг, который притягивает края или центр рамки к ближайшим линиям.
    #[must_use]
    pub fn snap_rect(&self, r: Rect) -> (Vec2, Vec<SnapLine>) {
        let mut offset = Vec2::ZERO;
        let mut lines = Vec::new();
        if let Some((d, x)) = Self::best(&self.xs, &[r.x0, r.center().x, r.x1], self.tol) {
            offset.x = d;
            lines.push(SnapLine::Vertical(x));
        }
        if let Some((d, y)) = Self::best(&self.ys, &[r.y0, r.center().y, r.y1], self.tol) {
            offset.y = d;
            lines.push(SnapLine::Horizontal(y));
        }
        (offset, lines)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn snapper() -> Snapper {
        let mut s = Snapper::new(1.0);
        s.add_canvas(&Canvas { width: 100, height: 100, ..Canvas::default() });
        s
    }

    #[test]
    fn rect_snaps_nearest_edge_or_center() {
        let s = snapper();
        // Левый край в 3 px от 0, центр по Y в 2 px от 50.
        let (off, lines) = s.snap_rect(Rect::new(3.0, 38.0, 23.0, 58.0));
        assert_eq!(off, Vec2::new(-3.0, 2.0));
        assert_eq!(lines, vec![SnapLine::Vertical(0.0), SnapLine::Horizontal(50.0)]);
        let (off, lines) = s.snap_rect(Rect::new(20.0, 20.0, 30.0, 30.0));
        assert_eq!(off, Vec2::ZERO);
        assert!(lines.is_empty());
    }

    #[test]
    fn point_prefers_nodes_then_lines() {
        let mut s = snapper();
        s.points.push(Point::new(30.0, 30.0));
        assert_eq!(s.snap_point(Point::new(33.0, 28.0)).0, Point::new(30.0, 30.0));
        assert_eq!(s.snap_point(Point::new(97.0, 70.0)).0, Point::new(100.0, 70.0));
    }
}
