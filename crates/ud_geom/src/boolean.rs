//! Булевы операции над заливками фигур, как «Обработка контуров» в Illustrator.
//!
//! Кривые сплющиваются в многоугольники, операцию считает `i_overlay`, а
//! контуры результата снова подгоняются кривыми Безье: углы (резкие изломы
//! ломаной) сохраняются как угловые узлы, гладкие участки — фиттингом.

use crate::fit_cubics;
use i_overlay::core::fill_rule::FillRule;
use i_overlay::core::overlay_rule::OverlayRule;
use i_overlay::float::single::SingleFloatOverlay;
use kurbo::{BezPath, CubicBez, PathEl, Point};

/// Операция над выделенными фигурами (снизу вверх по порядку отрисовки).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BoolOp {
    /// Объединение всех.
    Union,
    /// Нижняя фигура минус все верхние («Минус верхний»).
    Subtract,
    /// Общая часть всех.
    Intersect,
    /// Исключение: области, покрытые нечётное число раз.
    Exclude,
}

impl BoolOp {
    pub const ALL: [Self; 4] = [Self::Union, Self::Subtract, Self::Intersect, Self::Exclude];

    const fn rule(self) -> OverlayRule {
        match self {
            Self::Union => OverlayRule::Union,
            Self::Subtract => OverlayRule::Difference,
            Self::Intersect => OverlayRule::Intersect,
            Self::Exclude => OverlayRule::Xor,
        }
    }
}

/// Область: набор фигур, у каждой первый контур внешний, остальные — дыры.
pub type Region = Vec<Vec<Vec<[f64; 2]>>>;

/// Угол излома ломаной, начиная с которого вершина считается углом, а не частью кривой.
const CORNER_COS: f64 = 0.766; // cos 40°

/// Область, которую заливает путь `path` по своему правилу заливки.
/// Незамкнутые подпути замыкаются, как при заливке.
#[must_use]
pub fn region(path: &BezPath, even_odd: bool, tolerance: f64) -> Region {
    let contours = polylines(path, tolerance);
    let rule = if even_odd { FillRule::EvenOdd } else { FillRule::NonZero };
    // Самоналожение вычищается операцией «только субъект» с правилом заливки фигуры.
    contours.overlay(&Vec::<Vec<[f64; 2]>>::new(), OverlayRule::Subject, rule)
}

/// Замкнутые ломаные подпутей.
fn polylines(path: &BezPath, tolerance: f64) -> Vec<Vec<[f64; 2]>> {
    let mut contours: Vec<Vec<[f64; 2]>> = Vec::new();
    kurbo::flatten(path.iter(), tolerance, |el| match el {
        PathEl::MoveTo(p) => contours.push(vec![[p.x, p.y]]),
        PathEl::LineTo(p) => {
            if let Some(c) = contours.last_mut() {
                c.push([p.x, p.y]);
            }
        }
        _ => {}
    });
    contours.retain(|c| c.len() >= 3);
    contours
}

/// Операция над двумя путями одним проходом — без отдельной чистки самоналожений у путей
/// с ненулевым правилом. `even_odd` — правило заливки первого и второго пути.
/// Дыры результата обходятся в обратную сторону: его можно заливать по ненулевому правилу.
#[must_use]
pub fn combine_paths(a: &BezPath, b: &BezPath, even_odd: [bool; 2], op: BoolOp, tolerance: f64) -> Region {
    let contours = |path: &BezPath, even_odd: bool| {
        if even_odd {
            region(path, true, tolerance).into_iter().flatten().collect()
        } else {
            polylines(path, tolerance)
        }
    };
    contours(a, even_odd[0]).overlay(&contours(b, even_odd[1]), op.rule(), FillRule::NonZero)
}

/// Сводит области операцией `op`; `regions` — снизу вверх.
#[must_use]
pub fn combine(regions: Vec<Region>, op: BoolOp) -> Region {
    let mut iter = regions.into_iter();
    let Some(mut acc) = iter.next() else { return Vec::new() };
    for next in iter {
        acc = acc.overlay(&next, op.rule(), FillRule::NonZero);
    }
    acc
}

/// Контуры области кривыми Безье: каждый контур — замкнутая цепочка сегментов.
#[must_use]
pub fn fit_region(region: &Region, tolerance: f64) -> Vec<Vec<CubicBez>> {
    region
        .iter()
        .flatten()
        .map(|contour| fit_closed(&contour.iter().map(|&[x, y]| Point::new(x, y)).collect::<Vec<_>>(), tolerance))
        .filter(|c| !c.is_empty())
        .collect()
}

/// Замкнутая ломаная → кривые. Цепочка начинается в угле, если он есть,
/// иначе в первой вершине (шов там гладкий с точностью фиттинга).
fn fit_closed(points: &[Point], tolerance: f64) -> Vec<CubicBez> {
    let n = points.len();
    if n < 3 {
        return Vec::new();
    }
    let is_corner = |i: usize| {
        let (prev, cur, next) = (points[(i + n - 1) % n], points[i], points[(i + 1) % n]);
        let (a, b) = (cur - prev, next - cur);
        let len = a.hypot() * b.hypot();
        len < 1e-18 || a.dot(b) / len < CORNER_COS
    };
    let corners: Vec<usize> = (0..n).filter(|&i| is_corner(i)).collect();
    let start = corners.first().copied().unwrap_or(0);
    let mut out = Vec::new();
    let mut run = vec![points[start]];
    for k in 1..=n {
        let i = (start + k) % n;
        run.push(points[i]);
        if k == n || corners.binary_search(&i).is_ok() {
            if run.len() == 2 {
                // Прямой участок между углами: ровная линия без ручек.
                out.push(CubicBez::new(run[0], run[0], run[1], run[1]));
            } else {
                out.extend(fit_cubics(&run, tolerance));
            }
            run = vec![points[i]];
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use kurbo::{Circle, Rect, Shape};

    fn area(region: &Region) -> f64 {
        let ring = |c: &Vec<[f64; 2]>| {
            let s: f64 = (0..c.len())
                .map(|i| {
                    let ([x0, y0], [x1, y1]) = (c[i], c[(i + 1) % c.len()]);
                    x0 * y1 - x1 * y0
                })
                .sum();
            s.abs() / 2.0
        };
        region.iter().map(|shape| ring(&shape[0]) - shape[1..].iter().map(ring).sum::<f64>()).sum()
    }

    fn square(x: f64, y: f64) -> Region {
        region(&Rect::new(x, y, x + 10.0, y + 10.0).to_path(0.1), false, 0.05)
    }

    #[test]
    fn operations_on_overlapping_squares() {
        let (a, b) = (square(0.0, 0.0), square(5.0, 0.0));
        let close = |r: Region, want: f64| assert!((area(&r) - want).abs() < 1e-6, "{} != {want}", area(&r));
        close(combine(vec![a.clone(), b.clone()], BoolOp::Union), 150.0);
        close(combine(vec![a.clone(), b.clone()], BoolOp::Subtract), 50.0);
        close(combine(vec![a.clone(), b.clone()], BoolOp::Intersect), 50.0);
        close(combine(vec![a, b], BoolOp::Exclude), 100.0);
    }

    #[test]
    fn hole_survives_and_fitting_keeps_corners() {
        let outer = square(0.0, 0.0);
        let inner = region(&Rect::new(3.0, 3.0, 7.0, 7.0).to_path(0.1), false, 0.05);
        let ring = combine(vec![outer, inner], BoolOp::Subtract);
        assert_eq!(ring.len(), 1);
        assert_eq!(ring[0].len(), 2, "внешний контур и дыра");
        let curves = fit_region(&ring, 0.1);
        assert_eq!(curves.len(), 2);
        assert!(curves.iter().all(|c| c.len() == 4), "у квадрата четыре стороны: {curves:?}");
    }

    #[test]
    fn circle_is_refitted_with_few_curves() {
        let r = region(&Circle::new((0.0, 0.0), 50.0).to_path(0.01), false, 0.05);
        let curves = fit_region(&r, 0.1);
        assert_eq!(curves.len(), 1);
        assert!(curves[0].len() <= 12, "{} сегментов", curves[0].len());
    }
}
