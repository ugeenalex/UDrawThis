//! Аппроксимация полилинии кубическими Безье (алгоритм Шнайдера,
//! «An Algorithm for Automatically Fitting Digitized Curves», Graphics Gems, 1990).

use kurbo::{CubicBez, ParamCurve, ParamCurveDeriv, Point, Vec2};

const MAX_REPARAM_ITERATIONS: usize = 4;

/// Аппроксимирует точки цепочкой кубических кривых с максимальным
/// отклонением `tolerance` (в единицах координат). Соседние сегменты стыкуются.
#[must_use]
pub fn fit_cubics(points: &[Point], tolerance: f64) -> Vec<CubicBez> {
    let points = dedup(points);
    let mut out = Vec::new();
    match points.len() {
        0 | 1 => {}
        2 => out.push(line_cubic(points[0], points[1])),
        n => {
            let t1 = unit(points[1] - points[0]);
            let t2 = unit(points[n - 2] - points[n - 1]);
            fit_range(&points, t1, t2, tolerance.max(1e-3).powi(2), &mut out);
        }
    }
    out
}

fn dedup(points: &[Point]) -> Vec<Point> {
    let mut out: Vec<Point> = Vec::with_capacity(points.len());
    for &p in points {
        if out.last().is_none_or(|last| last.distance_squared(p) > 1e-12) {
            out.push(p);
        }
    }
    out
}

fn unit(v: Vec2) -> Vec2 {
    let len = v.hypot();
    if len > 1e-12 { v / len } else { Vec2::ZERO }
}

fn line_cubic(a: Point, b: Point) -> CubicBez {
    CubicBez::new(a, a.lerp(b, 1.0 / 3.0), a.lerp(b, 2.0 / 3.0), b)
}

fn fit_range(pts: &[Point], t1: Vec2, t2: Vec2, err_sq: f64, out: &mut Vec<CubicBez>) {
    let n = pts.len();
    if n == 2 {
        let dist = pts[0].distance(pts[1]) / 3.0;
        out.push(CubicBez::new(pts[0], pts[0] + t1 * dist, pts[1] + t2 * dist, pts[1]));
        return;
    }

    let mut u = chord_length_params(pts);
    let mut bez = generate_bezier(pts, &u, t1, t2);
    let (mut max_err, mut split) = max_error(pts, &bez, &u);
    if max_err < err_sq {
        out.push(bez);
        return;
    }

    // Небольшая ошибка — пробуем улучшить параметризацию методом Ньютона.
    if max_err < err_sq * 16.0 {
        for _ in 0..MAX_REPARAM_ITERATIONS {
            u = reparameterize(pts, &u, &bez);
            bez = generate_bezier(pts, &u, t1, t2);
            (max_err, split) = max_error(pts, &bez, &u);
            if max_err < err_sq {
                out.push(bez);
                return;
            }
        }
    }

    // Делим в точке наибольшей ошибки с общей касательной для гладкого стыка.
    let mut center = unit(pts[split - 1] - pts[split + 1]);
    if center == Vec2::ZERO {
        center = unit((pts[split] - pts[split - 1]).turn_90());
    }
    fit_range(&pts[..=split], t1, center, err_sq, out);
    fit_range(&pts[split..], -center, t2, err_sq, out);
}

fn chord_length_params(pts: &[Point]) -> Vec<f64> {
    let mut u = Vec::with_capacity(pts.len());
    u.push(0.0);
    for w in pts.windows(2) {
        let last = *u.last().expect("непустой");
        u.push(last + w[0].distance(w[1]));
    }
    let total = *u.last().expect("непустой");
    if total > 0.0 {
        u.iter_mut().for_each(|v| *v /= total);
    }
    u
}

fn bernstein(t: f64) -> [f64; 4] {
    let mt = 1.0 - t;
    [mt * mt * mt, 3.0 * t * mt * mt, 3.0 * t * t * mt, t * t * t]
}

/// Подбор длин ручек методом наименьших квадратов при заданных касательных.
fn generate_bezier(pts: &[Point], u: &[f64], t1: Vec2, t2: Vec2) -> CubicBez {
    let first = pts[0];
    let last = pts[pts.len() - 1];

    let (mut c00, mut c01, mut c11, mut x0, mut x1) = (0.0, 0.0, 0.0, 0.0, 0.0);
    for (&p, &t) in pts.iter().zip(u) {
        let b = bernstein(t);
        let a1 = t1 * b[1];
        let a2 = t2 * b[2];
        c00 += a1.dot(a1);
        c01 += a1.dot(a2);
        c11 += a2.dot(a2);
        let base = first.to_vec2() * (b[0] + b[1]) + last.to_vec2() * (b[2] + b[3]);
        let tmp = p.to_vec2() - base;
        x0 += a1.dot(tmp);
        x1 += a2.dot(tmp);
    }

    let det = c00 * c11 - c01 * c01;
    let (mut alpha_l, mut alpha_r) =
        if det.abs() > 1e-12 { ((x0 * c11 - x1 * c01) / det, (c00 * x1 - c01 * x0) / det) } else { (0.0, 0.0) };

    // Вырожденное решение — эвристика Вупа: треть длины хорды. Ручки длиннее хорды
    // тоже отбрасываются: на почти прямом штрихе МНК даёт огромные ручки вдоль
    // линии — в точках выборки ошибка мала, а кривая улетает далеко за концы.
    let seg_len = first.distance(last);
    let eps = 1e-6 * seg_len;
    if alpha_l < eps || alpha_r < eps || alpha_l > seg_len || alpha_r > seg_len {
        alpha_l = seg_len / 3.0;
        alpha_r = alpha_l;
    }
    CubicBez::new(first, first + t1 * alpha_l, last + t2 * alpha_r, last)
}

fn max_error(pts: &[Point], bez: &CubicBez, u: &[f64]) -> (f64, usize) {
    let n = pts.len();
    let mut split = n / 2;
    let mut max = 0.0;
    for i in 1..n - 1 {
        let d = bez.eval(u[i]).distance_squared(pts[i]);
        if d >= max {
            max = d;
            split = i;
        }
    }
    (max, split.clamp(1, n - 2))
}

fn reparameterize(pts: &[Point], u: &[f64], bez: &CubicBez) -> Vec<f64> {
    let d1 = bez.deriv();
    let d2 = d1.deriv();
    pts.iter()
        .zip(u)
        .map(|(&p, &t)| {
            let diff = bez.eval(t) - p;
            let q1 = d1.eval(t).to_vec2();
            let q2 = d2.eval(t).to_vec2();
            let denom = q1.dot(q1) + diff.dot(q2);
            if denom.abs() < 1e-12 { t } else { (t - diff.dot(q1) / denom).clamp(0.0, 1.0) }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use kurbo::ParamCurveNearest;

    fn max_deviation(points: &[Point], curves: &[CubicBez]) -> f64 {
        points
            .iter()
            .map(|&p| curves.iter().map(|c| c.nearest(p, 1e-6).distance_sq.sqrt()).fold(f64::INFINITY, f64::min))
            .fold(0.0, f64::max)
    }

    #[test]
    fn straight_line_is_one_segment() {
        let pts: Vec<_> = (0..20).map(|i| Point::new(f64::from(i), 2.0 * f64::from(i))).collect();
        let fit = fit_cubics(&pts, 0.5);
        assert_eq!(fit.len(), 1);
        assert!(max_deviation(&pts, &fit) < 0.5);
    }

    #[test]
    fn circle_arc_respects_tolerance_and_is_continuous() {
        let pts: Vec<_> = (0..=200)
            .map(|i| {
                let a = f64::from(i) / 200.0 * std::f64::consts::TAU * 0.9;
                Point::new(100.0 * a.cos(), 100.0 * a.sin())
            })
            .collect();
        let tol = 0.5;
        let fit = fit_cubics(&pts, tol);
        assert!(fit.len() > 1 && fit.len() < 20, "сегментов: {}", fit.len());
        assert!(max_deviation(&pts, &fit) < tol * 1.5);
        assert!(fit.windows(2).all(|w| w[0].p3 == w[1].p0));
        assert_eq!(fit[0].p0, pts[0]);
        assert_eq!(fit.last().unwrap().p3, *pts.last().unwrap());
    }

    #[test]
    fn degenerate_inputs() {
        assert!(fit_cubics(&[], 1.0).is_empty());
        assert!(fit_cubics(&[Point::ZERO], 1.0).is_empty());
        assert!(fit_cubics(&[Point::ZERO, Point::ZERO], 1.0).is_empty());
        assert_eq!(fit_cubics(&[Point::ZERO, Point::new(1.0, 0.0)], 1.0).len(), 1);
        // Возврат по той же линии (острый разворот) не должен зацикливаться.
        let zigzag = [Point::ZERO, Point::new(10.0, 0.0), Point::new(0.0, 0.0), Point::new(10.0, 0.0)];
        assert!(!fit_cubics(&zigzag, 0.1).is_empty());
    }
}

#[cfg(test)]
mod overshoot_tests {
    use super::*;
    use crate::StrokeSmoother;
    use kurbo::Shape;

    /// Быстрый зигзаг почти по прямой после сильного сглаживания: кривая не
    /// должна уходить за концы штриха.
    #[test]
    fn nearly_straight_stroke_does_not_overshoot() {
        for strength in [0.0, 0.5, 1.0] {
            let mut s = StrokeSmoother::new(strength, 1.0 / 1.12);
            for i in 0..31 {
                let x = 220.0 + f64::from(i) * 8.0;
                let y = 285.0 + f64::from(i % 2) * 22.0 + f64::from(i) * 2.7;
                s.push(Point::new(x, y));
            }
            s.finish(Point::new(460.0, 370.0));
            let points = s.into_points();
            let input = points.iter().fold(kurbo::Rect::from_points(points[0], points[0]), |r, &p| r.union_pt(p));
            let mut path = kurbo::BezPath::new();
            for c in fit_cubics(&points, 0.4 + 3.6 * strength) {
                path.extend(c.path_elements(0.1));
            }
            let out = path.bounding_box();
            assert!(input.inflate(10.0, 10.0).contains_rect(out), "{strength}: {out:?} вне {input:?}");
        }
    }
}
