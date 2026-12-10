//! Живые примитивы: эллипс, прямоугольник, многоугольник/звезда со скруглением углов.

use kurbo::{Affine, Arc, BezPath, Ellipse, Point, Rect, Shape, Vec2};
use serde::{Deserialize, Serialize};
use std::f64::consts::{FRAC_PI_2, PI, TAU};

/// Допуск аппроксимации эллипса и скруглений кривыми Безье.
const PRIMITIVE_TOLERANCE: f64 = 0.01;
/// Наибольшее число сторон многоугольника.
pub const MAX_SIDES: u8 = 64;
/// Наибольшее сведение лучей звезды к центру (1 — лучи-иглы, вырождается).
pub const MAX_PINCH: f64 = 0.95;

/// Живой примитив: остаётся параметрическим, пока его не превратят в контур.
///
/// Скругление углов: общий радиус и, если какой-то угол задан отдельно,
/// список радиусов по углам (`radii`, длина = числу углов). Поля с `serde(default)`
/// добавлены в 0.11, старые файлы читаются без них.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum Primitive {
    Ellipse {
        rect: Rect,
    },
    /// Углы по порядку: левый верхний, правый верхний, правый нижний, левый нижний.
    Rect {
        rect: Rect,
        /// Общий радиус скругления.
        radius: f64,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        radii: Vec<f64>,
    },
    /// Правильный многоугольник (треугольник — `sides = 3`) или звезда, если `pinch > 0`:
    /// между вершинами появляются внутренние, сведённые к центру. Первая вершина
    /// направлена вверх и повёрнута на `rotation`; углы идут по часовой стрелке,
    /// у звезды чётные — лучи, нечётные — впадины.
    Polygon {
        center: Point,
        /// Радиус описанной окружности.
        radius: f64,
        sides: u8,
        /// Сведение впадин к центру, `0..=MAX_PINCH`: 0 — многоугольник.
        #[serde(default)]
        pinch: f64,
        /// Поворот, радианы.
        #[serde(default)]
        rotation: f64,
        /// Общий радиус скругления.
        #[serde(default)]
        corner: f64,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        radii: Vec<f64>,
    },
}

/// Угол примитива для контрольной точки скругления.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CornerInfo {
    pub vertex: Point,
    /// Единичный вектор от вершины к центру дуги скругления.
    pub bisector: Vec2,
    /// Синус половины угла между сторонами: радиус = расстояние до центра дуги × `sin_half`.
    pub sin_half: f64,
    /// Тангенс половины угла: отступ скругления от вершины = радиус / `tan_half`.
    pub tan_half: f64,
    /// Заданный радиус.
    pub radius: f64,
    /// Радиус после подгонки под длины сторон (так угол и нарисован).
    pub effective: f64,
}

impl CornerInfo {
    /// Центр дуги скругления (у острого угла — сама вершина).
    #[must_use]
    pub fn arc_center(&self) -> Point {
        self.vertex + self.bisector * (self.effective / self.sin_half)
    }
}

impl Primitive {
    #[must_use]
    pub const fn rect(rect: Rect) -> Self {
        Self::Rect { rect, radius: 0.0, radii: Vec::new() }
    }

    #[must_use]
    pub const fn polygon(center: Point, radius: f64, sides: u8) -> Self {
        Self::Polygon { center, radius, sides, pinch: 0.0, rotation: 0.0, corner: 0.0, radii: Vec::new() }
    }

    pub fn translate(&mut self, delta: Vec2) {
        match self {
            Self::Ellipse { rect } | Self::Rect { rect, .. } => *rect = *rect + delta,
            Self::Polygon { center, .. } => *center += delta,
        }
    }

    /// Вершины углов; у эллипса углов нет.
    #[must_use]
    pub fn vertices(&self) -> Vec<Point> {
        match *self {
            Self::Ellipse { .. } => Vec::new(),
            Self::Rect { rect, .. } => vec![
                Point::new(rect.x0, rect.y0),
                Point::new(rect.x1, rect.y0),
                Point::new(rect.x1, rect.y1),
                Point::new(rect.x0, rect.y1),
            ],
            Self::Polygon { center, radius, sides, pinch, rotation, .. } => {
                let n = sides.clamp(3, MAX_SIDES);
                let star = pinch > 0.0;
                let count = if star { usize::from(n) * 2 } else { usize::from(n) };
                let inner = radius * (PI / f64::from(n)).cos() * (1.0 - pinch.min(MAX_PINCH));
                (0..count)
                    .map(|i| {
                        let angle = -FRAC_PI_2 + rotation + TAU * i as f64 / count as f64;
                        let r = if star && i % 2 == 1 { inner } else { radius };
                        center + Vec2::from_angle(angle) * r
                    })
                    .collect()
            }
        }
    }

    /// Число углов, которые можно скруглить.
    #[must_use]
    pub fn corner_count(&self) -> usize {
        match *self {
            Self::Ellipse { .. } => 0,
            Self::Rect { .. } => 4,
            Self::Polygon { sides, pinch, .. } => {
                let n = usize::from(sides.clamp(3, MAX_SIDES));
                if pinch > 0.0 { n * 2 } else { n }
            }
        }
    }

    /// Общий радиус и отдельные радиусы углов.
    fn rounding(&self) -> (f64, &[f64]) {
        match self {
            Self::Ellipse { .. } => (0.0, &[]),
            Self::Rect { radius, radii, .. } => (*radius, radii),
            Self::Polygon { corner, radii, .. } => (*corner, radii),
        }
    }

    fn rounding_mut(&mut self) -> Option<(&mut f64, &mut Vec<f64>)> {
        match self {
            Self::Ellipse { .. } => None,
            Self::Rect { radius, radii, .. } => Some((radius, radii)),
            Self::Polygon { corner, radii, .. } => Some((corner, radii)),
        }
    }

    /// Заданный радиус скругления угла `i`.
    #[must_use]
    pub fn corner_radius(&self, i: usize) -> f64 {
        let (all, each) = self.rounding();
        each.get(i).copied().unwrap_or(all)
    }

    /// Радиус всех углов, если он у них общий.
    #[must_use]
    pub fn uniform_corner_radius(&self) -> Option<f64> {
        let (all, each) = self.rounding();
        each.iter().all(|&r| (r - all).abs() < 1e-9).then_some(all)
    }

    /// Задать радиус всем углам (`None`) или одному (`Some(i)`).
    /// Если все отдельные радиусы снова равны, список сворачивается в общий.
    pub fn set_corner_radius(&mut self, target: Option<usize>, radius: f64) {
        let count = self.corner_count();
        let radius = radius.max(0.0);
        let Some((all, each)) = self.rounding_mut() else { return };
        match target {
            None => {
                *all = radius;
                each.clear();
            }
            Some(i) if i < count => {
                if each.len() != count {
                    *each = vec![*all; count];
                }
                each[i] = radius;
                if each.iter().all(|&r| (r - each[0]).abs() < 1e-9) {
                    *all = each[0];
                    each.clear();
                }
            }
            Some(_) => {}
        }
    }

    /// Число сторон многоугольника; отдельные радиусы сбрасываются — углов стало другое число.
    pub fn set_sides(&mut self, value: u8) {
        if let Self::Polygon { sides, radii, .. } = self {
            let value = value.clamp(3, MAX_SIDES);
            if *sides != value {
                *sides = value;
                radii.clear();
            }
        }
    }

    /// Сведение к центру; при переходе многоугольник ↔ звезда отдельные радиусы сбрасываются.
    pub fn set_pinch(&mut self, value: f64) {
        if let Self::Polygon { pinch, radii, .. } = self {
            let value = value.clamp(0.0, MAX_PINCH);
            if (*pinch > 0.0) != (value > 0.0) {
                radii.clear();
            }
            *pinch = value;
        }
    }

    /// Наибольший радиус, при котором скругления помещаются на сторонах без подгонки:
    /// общий для всех углов (`None`) или для угла `i` при нынешних радиусах соседей.
    #[must_use]
    pub fn max_corner_radius(&self, target: Option<usize>) -> f64 {
        let vertices = self.vertices();
        let n = vertices.len();
        if n < 3 {
            return 0.0;
        }
        let corners = self.corners();
        let edge = |i: usize| vertices[i].distance(vertices[(i + 1) % n]);
        // Отступ на единицу радиуса: 1 / tan(θ/2); у развёрнутого угла скругления нет.
        let cot = |i: usize| {
            let t = corners[i].tan_half;
            if t > 1e6 { 0.0 } else { 1.0 / t.max(1e-9) }
        };
        let limit = match target {
            None => (0..n).map(|i| edge(i) / (cot(i) + cot((i + 1) % n)).max(1e-12)).fold(f64::INFINITY, f64::min),
            Some(i) if i < n => {
                let (prev, next) = ((i + n - 1) % n, (i + 1) % n);
                let room_prev = edge(prev) - self.corner_radius(prev) * cot(prev);
                let room_next = edge(i) - self.corner_radius(next) * cot(next);
                room_prev.min(room_next).max(0.0) / cot(i).max(1e-12)
            }
            Some(_) => 0.0,
        };
        if limit.is_finite() { limit } else { 0.0 }
    }

    /// Углы с геометрией скругления; у эллипса — пусто.
    #[must_use]
    pub fn corners(&self) -> Vec<CornerInfo> {
        let vertices = self.vertices();
        let radii: Vec<f64> = (0..vertices.len()).map(|i| self.corner_radius(i)).collect();
        corner_geometry(&vertices, &radii)
    }

    #[must_use]
    pub fn to_bezpath(&self) -> BezPath {
        match self {
            Self::Ellipse { rect } => Ellipse::from_rect(*rect).to_path(PRIMITIVE_TOLERANCE),
            _ => rounded_polygon(&self.vertices(), &self.corners()),
        }
    }

    /// Тот же примитив после преобразования или `None`, если форма им не выражается.
    /// Прямоугольник переносит масштаб по осям (радиусы — по среднему масштабу,
    /// при отражении углы меняются местами), многоугольник — любое подобие:
    /// поворот, равномерный масштаб и отражение.
    pub(crate) fn transformed(&self, a: Affine) -> Option<Self> {
        let [m0, m1, m2, m3, _, _] = a.as_coeffs();
        let mut out = self.clone();
        match &mut out {
            Self::Ellipse { rect } => {
                axis_scale(a)?;
                *rect = a.transform_rect_bbox(*rect);
            }
            Self::Rect { rect, radius, radii } => {
                let (sx, sy) = axis_scale(a)?;
                *rect = a.transform_rect_bbox(*rect);
                let k = (sx * sy).abs().sqrt();
                *radius *= k;
                radii.iter_mut().for_each(|r| *r *= k);
                if radii.len() == 4 {
                    if sx < 0.0 {
                        radii.swap(0, 1);
                        radii.swap(2, 3);
                    }
                    if sy < 0.0 {
                        radii.swap(0, 3);
                        radii.swap(1, 2);
                    }
                }
            }
            Self::Polygon { center, radius, rotation, corner, radii, .. } => {
                let scale = m0.hypot(m1);
                let eps = 1e-9 * scale.max(1.0);
                let turn = (m0 - m3).abs() < eps && (m1 + m2).abs() < eps;
                let mirror = (m0 + m3).abs() < eps && (m1 - m2).abs() < eps;
                if scale < 1e-12 || !(turn || mirror) {
                    return None;
                }
                let phi = m1.atan2(m0);
                if turn {
                    *rotation += phi;
                } else {
                    // Отражение θ → φ − θ: вершины идут в обратном порядке, начиная с той же.
                    *rotation = phi + PI - *rotation;
                    if radii.len() > 1 {
                        radii[1..].reverse();
                    }
                }
                *rotation = rotation.rem_euclid(TAU);
                *center = a * *center;
                *radius *= scale;
                *corner *= scale;
                radii.iter_mut().for_each(|r| *r *= scale);
            }
        }
        Some(out)
    }
}

/// Масштаб по осям, если матрица не поворачивает и не скашивает.
pub(crate) fn axis_scale(a: Affine) -> Option<(f64, f64)> {
    let [sx, b, c, sy, _, _] = a.as_coeffs();
    (b.abs() < 1e-9 && c.abs() < 1e-9).then_some((sx, sy))
}

/// Геометрия скругления углов замкнутой ломаной. Отступ скругления от вершины
/// `d = r / tan(θ/2)`; если соседние отступы не помещаются на стороне, оба
/// уменьшаются пропорционально.
fn corner_geometry(vertices: &[Point], radii: &[f64]) -> Vec<CornerInfo> {
    let n = vertices.len();
    if n < 3 {
        return Vec::new();
    }
    let edge = |i: usize| vertices[i].distance(vertices[(i + 1) % n]);
    let mut corners: Vec<CornerInfo> = Vec::with_capacity(n);
    let mut offsets: Vec<f64> = Vec::with_capacity(n);
    for i in 0..n {
        let v = vertices[i];
        let prev = vertices[(i + n - 1) % n];
        let next = vertices[(i + 1) % n];
        let (u1, u2) = (unit(prev - v), unit(next - v));
        let cos = u1.dot(u2).clamp(-1.0, 1.0);
        let half = cos.acos() / 2.0;
        let (sin_half, tan_half) = (half.sin().max(1e-9), half.tan());
        let bisector = if (u1 + u2).hypot() > 1e-9 { unit(u1 + u2) } else { Vec2::new(-u1.y, u1.x) };
        let radius = radii.get(i).copied().unwrap_or(0.0).max(0.0);
        // У развёрнутого угла (стороны на одной прямой) скруглять нечего.
        let straight = !(1e-9..=1e6).contains(&tan_half);
        offsets.push(if straight { 0.0 } else { radius / tan_half });
        corners.push(CornerInfo { vertex: v, bisector, sin_half, tan_half, radius, effective: 0.0 });
    }
    let fit: Vec<f64> = (0..n)
        .map(|i| {
            let side = |a: usize, b: usize, len: f64| {
                let sum = offsets[a] + offsets[b];
                if sum > len { len / sum } else { 1.0 }
            };
            let p = (i + n - 1) % n;
            side(p, i, edge(p)).min(side(i, (i + 1) % n, edge(i)))
        })
        .collect();
    for (i, c) in corners.iter_mut().enumerate() {
        c.effective = if offsets[i] > 0.0 { offsets[i] * fit[i] * c.tan_half } else { 0.0 };
    }
    corners
}

fn unit(v: Vec2) -> Vec2 {
    let len = v.hypot();
    if len > 1e-12 { v / len } else { Vec2::ZERO }
}

/// Замкнутый контур по вершинам со скруглёнными дугами углами.
fn rounded_polygon(vertices: &[Point], corners: &[CornerInfo]) -> BezPath {
    let mut path = BezPath::new();
    let n = vertices.len();
    for (i, c) in corners.iter().enumerate() {
        if c.effective <= 1e-9 {
            if i == 0 {
                path.move_to(c.vertex)
            } else {
                path.line_to(c.vertex)
            }
            continue;
        }
        let prev = vertices[(i + n - 1) % n];
        let next = vertices[(i + 1) % n];
        let offset = c.effective / c.tan_half;
        let start = c.vertex + unit(prev - c.vertex) * offset;
        let end = c.vertex + unit(next - c.vertex) * offset;
        if i == 0 {
            path.move_to(start)
        } else {
            path.line_to(start)
        }
        let center = c.arc_center();
        let (from, to) = (start - center, end - center);
        let sweep = from.cross(to).atan2(from.dot(to));
        let arc = Arc::new(center, Vec2::splat(c.effective), from.atan2(), sweep, 0.0);
        arc.to_cubic_beziers(PRIMITIVE_TOLERANCE, |p1, p2, p| path.curve_to(p1, p2, p));
    }
    if !path.is_empty() {
        path.close_path();
    }
    path
}

#[cfg(test)]
mod tests {
    use super::*;

    fn assert_bbox(path: &BezPath, expect: Rect) {
        let b = path.bounding_box();
        let d =
            (b.x0 - expect.x0).abs() + (b.y0 - expect.y0).abs() + (b.x1 - expect.x1).abs() + (b.y1 - expect.y1).abs();
        assert!(d < 1e-9, "{b:?} != {expect:?}");
    }

    #[test]
    fn triangle_points_up() {
        let tri = Primitive::polygon(Point::ZERO, 10.0, 3).to_bezpath();
        assert!((tri.bounding_box().y0 + 10.0).abs() < 1e-9);
        assert_eq!(tri.segments().count(), 3);
    }

    #[test]
    fn star_alternates_outer_and_inner_vertices() {
        let mut star = Primitive::polygon(Point::ZERO, 10.0, 5);
        star.set_pinch(0.5);
        let v = star.vertices();
        assert_eq!(v.len(), 10);
        assert_eq!(star.corner_count(), 10);
        let inner = 10.0 * (PI / 5.0).cos() * 0.5;
        assert!((v[0].to_vec2().hypot() - 10.0).abs() < 1e-9);
        assert!((v[1].to_vec2().hypot() - inner).abs() < 1e-9);
    }

    #[test]
    fn rounded_rect_matches_kurbo() {
        let rect = Rect::new(0.0, 0.0, 40.0, 20.0);
        let mut p = Primitive::rect(rect);
        p.set_corner_radius(None, 5.0);
        let ours = p.to_bezpath();
        let theirs = kurbo::RoundedRect::from_rect(rect, 5.0).to_path(PRIMITIVE_TOLERANCE);
        assert!((ours.area() - theirs.area()).abs() < 0.05, "{} vs {}", ours.area(), theirs.area());
        assert_bbox(&ours, rect);
    }

    #[test]
    fn huge_radius_is_fitted_to_sides() {
        let mut p = Primitive::rect(Rect::new(0.0, 0.0, 20.0, 10.0));
        p.set_corner_radius(None, 100.0);
        assert!(p.corners().iter().all(|c| (c.effective - 5.0).abs() < 1e-9));
        assert!((p.max_corner_radius(None) - 5.0).abs() < 1e-9);
        assert_bbox(&p.to_bezpath(), Rect::new(0.0, 0.0, 20.0, 10.0));
    }

    #[test]
    fn single_corner_and_collapse() {
        let mut p = Primitive::polygon(Point::ZERO, 10.0, 3);
        p.set_corner_radius(Some(1), 2.0);
        assert_eq!(p.corner_radius(0), 0.0);
        assert_eq!(p.corner_radius(1), 2.0);
        assert_eq!(p.uniform_corner_radius(), None);
        p.set_corner_radius(Some(0), 2.0);
        p.set_corner_radius(Some(2), 2.0);
        assert_eq!(p.uniform_corner_radius(), Some(2.0));
        let Primitive::Polygon { radii, .. } = &p else { panic!() };
        assert!(radii.is_empty());
    }

    #[test]
    fn single_corner_limit_leaves_room_for_neighbours() {
        let mut star = Primitive::polygon(Point::ZERO, 100.0, 5);
        star.set_pinch(0.5);
        let all = star.max_corner_radius(None);
        star.set_corner_radius(None, all);
        // Все углы на пределе: скругление нарисовано как задано, без подгонки.
        assert!(star.corners().iter().all(|c| (c.effective - all).abs() < 1e-6));
        star.set_corner_radius(None, all / 2.0);
        let one = star.max_corner_radius(Some(1));
        assert!(one > all / 2.0);
        star.set_corner_radius(Some(1), one);
        let corners = star.corners();
        assert!(corners.iter().enumerate().all(|(i, c)| (c.effective - star.corner_radius(i)).abs() < 1e-6));
    }

    #[test]
    fn rounding_shrinks_triangle() {
        let sharp = Primitive::polygon(Point::ZERO, 10.0, 3);
        let mut round = sharp.clone();
        round.set_corner_radius(None, 2.0);
        assert!(round.to_bezpath().area().abs() < sharp.to_bezpath().area().abs());
        // Дуга касается сторон: центр на расстоянии r от вершины × 1/sin(30°).
        let c = round.corners()[0];
        assert!((c.arc_center().distance(c.vertex) - 4.0).abs() < 1e-9);
    }

    #[test]
    fn polygon_keeps_parameters_under_rotation_and_mirror() {
        let mut p = Primitive::polygon(Point::new(5.0, 5.0), 10.0, 5);
        p.set_pinch(0.4);
        p.set_corner_radius(Some(1), 1.5);
        let a = Affine::rotate_about(0.7, Point::new(1.0, 2.0)) * Affine::scale(2.0);
        let rotated = p.transformed(a).expect("подобие");
        let expect: Vec<Point> = p.vertices().iter().map(|&v| a * v).collect();
        for (x, y) in rotated.vertices().iter().zip(&expect) {
            assert!(x.distance(*y) < 1e-6);
        }
        assert!((rotated.corner_radius(1) - 3.0).abs() < 1e-9);

        let mirrored = p.transformed(Affine::FLIP_X).expect("отражение");
        let flipped: Vec<Point> = p.vertices().iter().map(|&v| Affine::FLIP_X * v).collect();
        let got = mirrored.vertices();
        let m = got.len();
        for i in 0..m {
            assert!(got[i].distance(flipped[(m - i) % m]) < 1e-6, "вершина {i}");
            assert!((mirrored.corner_radius(i) - p.corner_radius((m - i) % m)).abs() < 1e-9);
        }
        assert!(p.transformed(Affine::scale_non_uniform(2.0, 1.0)).is_none());
    }

    #[test]
    fn rect_mirror_swaps_corner_radii() {
        let mut p = Primitive::rect(Rect::new(0.0, 0.0, 10.0, 10.0));
        p.set_corner_radius(Some(0), 3.0);
        let out = p.transformed(Affine::FLIP_X).unwrap();
        assert_eq!(out.corner_radius(1), 3.0);
        let out = p.transformed(Affine::FLIP_Y).unwrap();
        assert_eq!(out.corner_radius(3), 3.0);
        let out = p.transformed(Affine::scale_non_uniform(2.0, 0.5)).unwrap();
        assert!((out.corner_radius(0) - 3.0).abs() < 1e-9);
    }

    #[test]
    fn old_files_without_new_fields_still_load() {
        let poly: Primitive = ron::from_str("Polygon(center: (x: 1.0, y: 2.0), radius: 3.0, sides: 3)").unwrap();
        assert_eq!(poly, Primitive::polygon(Point::new(1.0, 2.0), 3.0, 3));
        let rect: Primitive = ron::from_str("Rect(rect: (x0: 0.0, y0: 0.0, x1: 1.0, y1: 1.0), radius: 0.5)").unwrap();
        assert_eq!(rect.uniform_corner_radius(), Some(0.5));
    }
}
