use kurbo::{BezPath, CubicBez, Ellipse, Point, Rect, RoundedRect, Shape, Vec2};
use serde::{Deserialize, Serialize};

/// Тип узла контура: определяет, как ведут себя ручки при редактировании.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum NodeType {
    /// Ручки независимы (излом).
    #[default]
    Corner,
    /// Ручки коллинеарны (гладкий узел).
    Smooth,
}

/// Узел кривой Безье. Ручки хранятся как смещения от `pos`;
/// нулевое смещение означает отсутствие ручки.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct BezierNode {
    pub pos: Point,
    pub handle_in: Vec2,
    pub handle_out: Vec2,
    pub kind: NodeType,
}

impl BezierNode {
    #[must_use]
    pub const fn corner(pos: Point) -> Self {
        Self { pos, handle_in: Vec2::ZERO, handle_out: Vec2::ZERO, kind: NodeType::Corner }
    }

    /// Гладкий узел с симметричными ручками.
    #[must_use]
    pub fn smooth(pos: Point, handle_out: Vec2) -> Self {
        Self { pos, handle_in: -handle_out, handle_out, kind: NodeType::Smooth }
    }

    #[must_use]
    pub fn in_point(&self) -> Point {
        self.pos + self.handle_in
    }

    #[must_use]
    pub fn out_point(&self) -> Point {
        self.pos + self.handle_out
    }
}

/// Редактируемый контур из узлов Безье — исходная форма для Spline и Pencil.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct BezierPath {
    pub nodes: Vec<BezierNode>,
    pub closed: bool,
}

impl BezierPath {
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.nodes.is_empty()
    }

    /// Строит контур из цепочки кубических сегментов (результат фиттинга).
    /// Соседние сегменты должны стыковаться: `a.p3 == b.p0`.
    #[must_use]
    pub fn from_cubics(cubics: &[CubicBez]) -> Self {
        let Some(first) = cubics.first() else {
            return Self::default();
        };
        let mut nodes = Vec::with_capacity(cubics.len() + 1);
        let mut start = BezierNode::corner(first.p0);
        start.handle_out = first.p1 - first.p0;
        nodes.push(start);
        for (i, c) in cubics.iter().enumerate() {
            let mut node = BezierNode::corner(c.p3);
            node.handle_in = c.p2 - c.p3;
            if let Some(next) = cubics.get(i + 1) {
                node.handle_out = next.p1 - next.p0;
                node.kind = if is_collinear(node.handle_in, node.handle_out) {
                    NodeType::Smooth
                } else {
                    NodeType::Corner
                };
            }
            nodes.push(node);
        }
        Self { nodes, closed: false }
    }

    /// Кривая для рендера и хит-теста.
    #[must_use]
    pub fn to_bezpath(&self) -> BezPath {
        let mut path = BezPath::new();
        let Some(first) = self.nodes.first() else {
            return path;
        };
        path.move_to(first.pos);
        for pair in self.nodes.windows(2) {
            push_segment(&mut path, &pair[0], &pair[1]);
        }
        if self.closed && self.nodes.len() > 1 {
            if let Some(last) = self.nodes.last() {
                push_segment(&mut path, last, first);
            }
            path.close_path();
        }
        path
    }
}

fn push_segment(path: &mut BezPath, a: &BezierNode, b: &BezierNode) {
    if a.handle_out == Vec2::ZERO && b.handle_in == Vec2::ZERO {
        path.line_to(b.pos);
    } else {
        path.curve_to(a.out_point(), b.in_point(), b.pos);
    }
}

fn is_collinear(a: Vec2, b: Vec2) -> bool {
    let (la, lb) = (a.hypot(), b.hypot());
    if la < 1e-9 || lb < 1e-9 {
        return false;
    }
    // Ручки противоположны: косинус угла между ними близок к -1.
    a.dot(b) / (la * lb) < -0.999
}

/// Сырой отсчёт ввода для Free Hand: хранится, чтобы перефиттить штрих
/// с другим сглаживанием и позже использовать давление в кистях.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct StrokeSample {
    pub pos: Point,
    pub pressure: f32,
    /// Время от начала штриха, секунды.
    pub t: f32,
}

/// Живой примитив: остаётся параметрическим, пока его не превратят в контур.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub enum Primitive {
    Ellipse { rect: Rect },
    Rect { rect: Rect, radius: f64 },
    /// Правильный многоугольник, вершина направлена вверх; треугольник — `sides = 3`.
    Polygon { center: Point, radius: f64, sides: u8 },
}

/// Допуск аппроксимации эллипса и скруглений кривыми Безье.
const PRIMITIVE_TOLERANCE: f64 = 0.01;

impl Primitive {
    #[must_use]
    pub fn to_bezpath(&self) -> BezPath {
        match *self {
            Self::Ellipse { rect } => Ellipse::from_rect(rect).to_path(PRIMITIVE_TOLERANCE),
            Self::Rect { rect, radius } if radius > 0.0 => {
                RoundedRect::from_rect(rect, radius).to_path(PRIMITIVE_TOLERANCE)
            }
            Self::Rect { rect, .. } => rect.to_path(PRIMITIVE_TOLERANCE),
            Self::Polygon { center, radius, sides } => {
                let n = sides.max(3);
                let mut path = BezPath::new();
                for i in 0..n {
                    let angle = std::f64::consts::TAU * f64::from(i) / f64::from(n) - std::f64::consts::FRAC_PI_2;
                    let p = center + Vec2::from_angle(angle) * radius;
                    if i == 0 { path.move_to(p) } else { path.line_to(p) }
                }
                path.close_path();
                path
            }
        }
    }
}

/// Исходная, редактируемая геометрия фигуры.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum Geometry {
    Bezier(BezierPath),
    Freehand {
        samples: Vec<StrokeSample>,
        /// Сглаживание 0..=1, с которым получен `fitted`.
        smoothing: f32,
        fitted: BezierPath,
    },
    Primitive(Primitive),
}

impl Geometry {
    /// Контур, который рисуется и экспортируется.
    #[must_use]
    pub fn to_bezpath(&self) -> BezPath {
        match self {
            Self::Bezier(path) | Self::Freehand { fitted: path, .. } => path.to_bezpath(),
            Self::Primitive(p) => p.to_bezpath(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use kurbo::PathEl;

    #[test]
    fn straight_segments_become_lines() {
        let path = BezierPath {
            nodes: vec![BezierNode::corner(Point::ZERO), BezierNode::corner(Point::new(10.0, 0.0))],
            closed: false,
        };
        let els: Vec<_> = path.to_bezpath().elements().to_vec();
        assert_eq!(els, vec![PathEl::MoveTo(Point::ZERO), PathEl::LineTo(Point::new(10.0, 0.0))]);
    }

    #[test]
    fn from_cubics_keeps_endpoints_and_smoothness() {
        let a = CubicBez::new((0.0, 0.0), (1.0, 1.0), (2.0, 1.0), (3.0, 0.0));
        let b = CubicBez::new((3.0, 0.0), (4.0, -1.0), (5.0, -1.0), (6.0, 0.0));
        let path = BezierPath::from_cubics(&[a, b]);
        assert_eq!(path.nodes.len(), 3);
        assert_eq!(path.nodes[1].kind, NodeType::Smooth);
        let segs: Vec<_> = path.to_bezpath().segments().collect();
        assert_eq!(segs.len(), 2);
    }

    #[test]
    fn triangle_points_up() {
        let tri = Primitive::Polygon { center: Point::new(0.0, 0.0), radius: 10.0, sides: 3 }.to_bezpath();
        let bbox = tri.bounding_box();
        assert!((bbox.y0 + 10.0).abs() < 1e-9, "вершина сверху: {bbox:?}");
        assert_eq!(tri.segments().count(), 3);
    }

    #[test]
    fn closed_path_has_closing_segment() {
        let path = BezierPath {
            nodes: vec![
                BezierNode::corner(Point::ZERO),
                BezierNode::corner(Point::new(10.0, 0.0)),
                BezierNode::corner(Point::new(0.0, 10.0)),
            ],
            closed: true,
        };
        assert_eq!(path.to_bezpath().segments().count(), 3);
    }
}
