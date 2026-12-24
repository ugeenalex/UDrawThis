//! Кисти по контуру: путь + ширина + параметры кисти → контур для заливки.
//!
//! Контур строится как объединение «штампов»: четырёхугольник на каждый
//! участок ломаной и форма кончика в каждой вершине. Все части обходятся в
//! одном направлении, поэтому заливка `NonZero` даёт их объединение без
//! дыр на крутых поворотах — в отличие от наивного смещения контура.

mod ribbon;

pub use ribbon::{Ribbon, ribbon};

use kurbo::{BezPath, Point, Shape, Vec2};
use std::f64::consts::TAU;
use ud_model::{BrushKind, FillRule, StrokeAlign, StrokeSample, TextureFlow};

/// Минимальная полуширина, ниже которой штамп не рисуется.
const MIN_HALF_WIDTH: f64 = 1e-3;

/// Кончик кисти в точке пути.
#[derive(Clone, Copy, Debug)]
enum Tip {
    Circle {
        radius: f64,
    },
    /// Эллипс с полуосями `a` вдоль `u` и `b` вдоль `v`.
    Ellipse {
        a: f64,
        b: f64,
        u: Vec2,
        v: Vec2,
    },
}

impl Tip {
    /// Опорная точка кончика в направлении нормали `n` (единичный вектор):
    /// самая дальняя точка формы вдоль `n`.
    fn support(self, n: Vec2) -> Vec2 {
        match self {
            Self::Circle { radius } => n * radius,
            Self::Ellipse { a, b, u, v } => {
                let (nu, nv) = (n.dot(u), n.dot(v));
                let h = (a * a * nu * nu + b * b * nv * nv).sqrt().max(1e-12);
                (u * (a * a * nu) + v * (b * b * nv)) / h
            }
        }
    }

    fn is_visible(self) -> bool {
        match self {
            Self::Circle { radius } => radius > MIN_HALF_WIDTH,
            Self::Ellipse { a, b, .. } => a.min(b) > MIN_HALF_WIDTH,
        }
    }

    /// Форма кончика с той же ориентацией обхода, что и четырёхугольники участков
    /// (положительная площадь), иначе NonZero гасит перекрытия.
    fn push_shape(self, center: Point, tolerance: f64, out: &mut BezPath) {
        let radius = match self {
            Self::Circle { radius } => radius,
            Self::Ellipse { a, .. } => a,
        };
        let steps = segments_for_radius(radius, tolerance);
        for i in 0..steps {
            let t = TAU * f64::from(i) / f64::from(steps);
            let (s, c) = t.sin_cos();
            let p = match self {
                Self::Circle { radius } => center + Vec2::new(c, s) * radius,
                Self::Ellipse { a, b, u, v } => center + u * (a * c) + v * (b * s),
            };
            if i == 0 { out.move_to(p) } else { out.line_to(p) }
        }
        out.close_path();
    }
}

/// Сколько отрезков нужно окружности радиуса `r`, чтобы отклонение было меньше `tol`.
fn segments_for_radius(r: f64, tol: f64) -> u32 {
    let ratio = (1.0 - tol / r.max(tol)).clamp(-1.0, 1.0);
    let n = (TAU / (2.0 * ratio.acos()).max(1e-3)).ceil();
    // Значение уже ограничено диапазоном, усечение безопасно.
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let n = n.clamp(6.0, 64.0) as u32;
    n
}

/// Ломаная одного подпути с накопленной длиной.
struct Polyline {
    points: Vec<Point>,
    closed: bool,
}

/// Вершин на длину пути для плавного профиля сужения.
const PROFILE_SAMPLES: f64 = 96.0;

impl Polyline {
    /// Дробит длинные участки: ширина профиля задаётся в вершинах,
    /// и прямой отрезок из двух точек иначе потерял бы середину.
    fn resample(&mut self, tolerance: f64) {
        let total: f64 = self.points.windows(2).map(|w| w[0].distance(w[1])).sum();
        let step = (total / PROFILE_SAMPLES).max(tolerance * 4.0);
        let mut out = Vec::with_capacity(self.points.len());
        for w in self.points.windows(2) {
            let len = w[0].distance(w[1]);
            // Число шагов неотрицательно и ограничено длиной пути.
            #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
            let n = (len / step).ceil().max(1.0) as u32;
            out.extend((0..n).map(|i| w[0].lerp(w[1], f64::from(i) / f64::from(n))));
        }
        out.extend(self.points.last().copied());
        self.points = out;
    }
}

fn flatten(path: &BezPath, tolerance: f64) -> Vec<Polyline> {
    let mut out: Vec<Polyline> = Vec::new();
    kurbo::flatten(path.iter(), tolerance, |el| match el {
        kurbo::PathEl::MoveTo(p) => out.push(Polyline { points: vec![p], closed: false }),
        kurbo::PathEl::LineTo(p) => {
            if let Some(line) = out.last_mut()
                && line.points.last().is_none_or(|last| last.distance(p) > 1e-9)
            {
                line.points.push(p);
            }
        }
        kurbo::PathEl::ClosePath => {
            if let Some(line) = out.last_mut() {
                if line.points.len() > 1 && line.points[0].distance(*line.points.last().expect("непусто")) < 1e-9
                {
                    line.points.pop();
                }
                line.closed = true;
            }
        }
        _ => {}
    });
    out
}

/// Множитель ширины профильной кисти в относительной позиции `t` (0..=1).
fn profile_factor(t: f64, start: f64, end: f64, min: f64) -> f64 {
    // Плавный разгон: 1 − (1 − x)², без излома в конце сужения.
    let ease = |x: f64| 1.0 - (1.0 - x.clamp(0.0, 1.0)).powi(2);
    let rise = if start > 1e-6 { ease(t / start) } else { 1.0 };
    let fall = if end > 1e-6 { ease((1.0 - t) / end) } else { 1.0 };
    min + (1.0 - min) * rise.min(fall)
}

fn tip_at(kind: &BrushKind, half: f64, t: f64) -> Tip {
    match *kind {
        BrushKind::Profile { taper_start, taper_end, taper_min } => {
            let factor = profile_factor(t, f64::from(taper_start), f64::from(taper_end), f64::from(taper_min));
            Tip::Circle { radius: half * factor }
        }
        BrushKind::Calligraphic { angle, roundness } => {
            let u = Vec2::from_angle(f64::from(angle).to_radians());
            Tip::Ellipse { a: half, b: half * f64::from(roundness).clamp(0.05, 1.0), u, v: u.turn_90() }
        }
        BrushKind::Stamp { .. } => Tip::Circle { radius: half },
    }
}

/// Самая тонкая доля ширины при почти нулевом нажиме: штрих не рвётся.
const MIN_PRESSURE_FACTOR: f64 = 0.05;
/// Окно сглаживания давления (отсчётов): датчик пера шумит.
const PRESSURE_SMOOTHING: usize = 2;

/// Нажим пера вдоль штриха: множитель ширины по доле длины пути (0..=1).
#[derive(Clone, Debug, PartialEq)]
pub struct PressureProfile {
    /// Доли длины, по возрастанию, и давление в них.
    points: Vec<(f64, f64)>,
}

impl PressureProfile {
    /// Профиль по отсчётам ввода. `None` — нажима не было (мышь: везде 1.0).
    #[must_use]
    pub fn from_samples(samples: &[StrokeSample]) -> Option<Self> {
        if samples.iter().all(|s| s.pressure >= 0.999) {
            return None;
        }
        let mut length = 0.0;
        let mut raw = Vec::with_capacity(samples.len());
        for (i, s) in samples.iter().enumerate() {
            if i > 0 {
                length += samples[i - 1].pos.distance(s.pos);
            }
            raw.push((length, f64::from(s.pressure.clamp(0.0, 1.0))));
        }
        let smoothed = (0..raw.len()).map(|i| {
            let window = &raw[i.saturating_sub(PRESSURE_SMOOTHING)..(i + PRESSURE_SMOOTHING + 1).min(raw.len())];
            // Окно не длиннее 5 отсчётов: перевод в f64 точен.
            #[allow(clippy::cast_precision_loss)]
            let n = window.len() as f64;
            window.iter().map(|&(_, p)| p).sum::<f64>() / n
        });
        let points =
            raw.iter().zip(smoothed).map(|(&(len, _), p)| (if length > 0.0 { len / length } else { 0.0 }, p)).collect();
        Some(Self { points })
    }

    /// Множитель ширины в доле длины `t`.
    #[must_use]
    pub fn factor(&self, t: f64) -> f64 {
        let i = self.points.partition_point(|&(pt, _)| pt < t);
        let p = match (i.checked_sub(1).and_then(|j| self.points.get(j)), self.points.get(i)) {
            (Some(&(t0, p0)), Some(&(t1, p1))) if t1 > t0 => p0 + (p1 - p0) * (t - t0) / (t1 - t0),
            (_, Some(&(_, p))) | (Some(&(_, p)), None) => p,
            (None, None) => 1.0,
        };
        p.clamp(MIN_PRESSURE_FACTOR, 1.0)
    }
}

/// Положение обводки и правило заливки: по ним видно, где у контура внутренняя сторона.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Placement {
    pub align: StrokeAlign,
    pub rule: FillRule,
}

/// Куда сдвинута обводка от оси подпути `line`: 1 — в сторону нормали (`turn_90`), −1 — против,
/// 0 — по центру. Сторона решается большинством проб: у самопересечений она местами меняется.
fn shift_side(line: &Polyline, path: &BezPath, place: Placement) -> f64 {
    const PROBES: usize = 9;
    if place.align == StrokeAlign::Center || line.points.len() < 3 {
        return 0.0;
    }
    let pts = &line.points;
    let n = pts.len();
    let b = path.bounding_box();
    let step = b.width().max(b.height()) * 1e-4;
    let filled = |p: Point| match place.rule {
        FillRule::NonZero => path.winding(p) != 0,
        FillRule::EvenOdd => path.winding(p) % 2 != 0,
    };
    let votes: i32 = (0..PROBES)
        .map(|k| {
            let i = k * n / PROBES;
            let (a, b) = (pts[i], pts[(i + 1) % n]);
            if a.distance(b) < 1e-9 {
                return 0;
            }
            let normal = (b - a).normalize().turn_90() * step;
            let mid = a.midpoint(b);
            i32::from(filled(mid + normal)) - i32::from(filled(mid - normal))
        })
        .sum();
    let inner = if votes >= 0 { 1.0 } else { -1.0 };
    if place.align == StrokeAlign::Inside { inner } else { -inner }
}

/// Штамп текстурной кисти: центр и угол направления пути (радианы).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Stamp {
    pub center: Point,
    pub angle: f64,
    /// Доля длины подпути (0..=1): по ней берётся нажим пера.
    pub t: f64,
    /// Сдвиг поперёк пути: ±1 — на полразмера к нормали или от неё, 0 — по центру.
    pub side: f64,
}

/// Минимальный шаг штампов в единицах документа: защита от миллионов штампов.
const MIN_STAMP_STEP: f64 = 0.25;

/// Штампы вдоль `path` через каждые `step` единиц длины, начиная с начала подпути.
#[must_use]
pub fn stamps(path: &BezPath, step: f64, place: Placement, tolerance: f64) -> Vec<Stamp> {
    let step = step.max(MIN_STAMP_STEP);
    let mut out = Vec::new();
    for line in flatten(path, tolerance) {
        let side = shift_side(&line, path, place);
        let pts = &line.points;
        let mut segments: Vec<(Point, Point)> = pts.windows(2).map(|w| (w[0], w[1])).collect();
        if line.closed && pts.len() > 2 {
            segments.push((pts[pts.len() - 1], pts[0]));
        }
        let Some(&(first, first_end)) = segments.first() else {
            // Одиночная точка: один штамп.
            out.extend(pts.first().map(|&center| Stamp { center, angle: 0.0, t: 0.0, side }));
            continue;
        };
        let total: f64 = segments.iter().map(|(a, b)| a.distance(*b)).sum();
        let fraction = |s: f64| if total > 0.0 { (s / total).clamp(0.0, 1.0) } else { 0.0 };
        out.push(Stamp { center: first, angle: (first_end - first).atan2(), t: 0.0, side });
        // Пройденная длина до начала текущего участка.
        let mut before = 0.0;
        // Сколько длины осталось пройти до следующего штампа.
        let mut until_next = step;
        for (a, b) in segments {
            let d = b - a;
            let len = d.hypot();
            if len < 1e-12 {
                continue;
            }
            let angle = d.atan2();
            let mut walked = 0.0;
            while len - walked >= until_next {
                walked += until_next;
                out.push(Stamp { center: a + d * (walked / len), angle, t: fraction(before + walked), side });
                until_next = step;
            }
            until_next -= len - walked;
            before += len;
        }
    }
    out
}

/// Шаг штампов кисти `Stamp` при ширине обводки `width`.
#[must_use]
pub fn stamp_step(spacing: f32, width: f64) -> f64 {
    f64::from(spacing).clamp(0.05, 4.0) * width
}

/// Контур мазка кистью вдоль `path` шириной `width`.
#[must_use]
pub fn outline(path: &BezPath, width: f64, kind: &BrushKind, tolerance: f64) -> BezPath {
    outline_with_pressure(path, width, kind, None, tolerance)
}

/// Контур мазка с нажимом пера: ширина умножается на `pressure` вдоль пути.
/// Простая обводка с нажимом — это профильная кисть без сужений.
#[must_use]
pub fn outline_with_pressure(
    path: &BezPath,
    width: f64,
    kind: &BrushKind,
    pressure: Option<&PressureProfile>,
    tolerance: f64,
) -> BezPath {
    let mut out = BezPath::new();
    let half = width * 0.5;
    if half <= MIN_HALF_WIDTH {
        return out;
    }
    if let BrushKind::Stamp { flow: TextureFlow::Stamps, spacing, .. } = *kind {
        // Для выделения и габаритов хватает квадратов штампов.
        for stamp in stamps(path, stamp_step(spacing, width), Placement::default(), tolerance) {
            let side = width * pressure.map_or(1.0, |p| p.factor(stamp.t));
            let rect = kurbo::Rect::from_center_size(stamp.center, (side, side));
            out.extend(rect.path_elements(tolerance));
        }
        return out;
    }
    // Ширина меняется вдоль пути: ломаной нужны частые вершины.
    let tapered = matches!(kind, BrushKind::Profile { .. }) || pressure.is_some();
    for mut line in flatten(path, tolerance) {
        if tapered {
            // Замкнутый контур сужается в первом узле, как в Illustrator: обходим его
            // как открытый, который начинается и кончается в одной точке.
            if line.closed && line.points.len() > 2 {
                line.points.push(line.points[0]);
                line.closed = false;
            }
            line.resample(tolerance);
        }
        stamp_polyline(&line, half, kind, pressure, tolerance, &mut out);
    }
    out
}

fn stamp_polyline(
    line: &Polyline,
    half: f64,
    kind: &BrushKind,
    pressure: Option<&PressureProfile>,
    tolerance: f64,
    out: &mut BezPath,
) {
    let pts = &line.points;
    let mut lengths = Vec::with_capacity(pts.len() + 1);
    lengths.push(0.0);
    for w in pts.windows(2) {
        lengths.push(lengths.last().copied().unwrap_or(0.0) + w[0].distance(w[1]));
    }
    let segment_count = if line.closed && pts.len() > 2 { pts.len() } else { pts.len() - 1 };
    let total = if line.closed && pts.len() > 2 {
        lengths.last().copied().unwrap_or(0.0) + pts[pts.len() - 1].distance(pts[0])
    } else {
        lengths.last().copied().unwrap_or(0.0)
    };
    let tips: Vec<Tip> = lengths[..pts.len()]
        .iter()
        .map(|&s| {
            let t = if total > 0.0 { s / total } else { 0.0 };
            tip_at(kind, half * pressure.map_or(1.0, |p| p.factor(t)), t)
        })
        .collect();

    for (p, tip) in pts.iter().zip(&tips) {
        if tip.is_visible() {
            tip.push_shape(*p, tolerance, out);
        }
    }
    for i in 0..segment_count {
        let j = (i + 1) % pts.len();
        let (p0, p1) = (pts[i], pts[j]);
        let d = p1 - p0;
        if d.hypot() < 1e-12 {
            continue;
        }
        let dir = d.normalize();
        let n = dir.turn_90();
        let (s0, s1) = (tips[i].support(n), tips[j].support(n));
        // Обход «правая сторона вперёд, левая назад» даёт положительную площадь, как у кончиков.
        out.move_to(p0 - s0);
        out.line_to(p1 - s1);
        out.line_to(p1 + s1);
        out.line_to(p0 + s0);
        out.close_path();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(len: f64) -> BezPath {
        let mut p = BezPath::new();
        p.move_to((0.0, 0.0));
        p.line_to((len, 0.0));
        p
    }

    #[test]
    fn closed_path_tapers_at_first_node() {
        let mut square = BezPath::new();
        square.move_to((0.0, 0.0));
        square.line_to((100.0, 0.0));
        square.line_to((100.0, 100.0));
        square.line_to((0.0, 100.0));
        square.close_path();
        let kind = BrushKind::Profile { taper_start: 0.2, taper_end: 0.2, taper_min: 0.0 };
        let out = outline(&square, 10.0, &kind, 0.05);
        // У первого узла (0, 0) мазок сходит на нет, на середине стороны — полная ширина.
        let wide = Point::new(104.0, 50.0);
        for near_start in [Point::new(3.0, 10.0), Point::new(10.0, 3.0)] {
            assert!(out.winding(near_start) == 0, "у начала сужение: {near_start:?}");
        }
        assert!(out.winding(wide) != 0, "в середине полная ширина");
    }

    #[test]
    fn profile_tapers_to_zero_at_ends() {
        assert!(profile_factor(0.0, 0.3, 0.3, 0.0).abs() < 1e-9);
        assert!((profile_factor(0.5, 0.3, 0.3, 0.0) - 1.0).abs() < 1e-9);
        assert!(profile_factor(1.0, 0.3, 0.3, 0.0).abs() < 1e-9);
        assert!((profile_factor(0.0, 0.3, 0.3, 0.4) - 0.4).abs() < 1e-9);
    }

    #[test]
    fn profile_outline_has_full_width_in_middle() {
        let kind = BrushKind::Profile { taper_start: 0.2, taper_end: 0.2, taper_min: 0.0 };
        let mut path = BezPath::new();
        path.move_to((0.0, 0.0));
        path.curve_to((30.0, 0.0), (70.0, 0.0), (100.0, 0.0));
        let out = outline(&path, 10.0, &kind, 0.05);
        let b = out.bounding_box();
        assert!((b.y0 + 5.0).abs() < 0.1 && (b.y1 - 5.0).abs() < 0.1, "{b:?}");
        assert!(out.contains(Point::new(50.0, 4.0)));
        assert!(!out.contains(Point::new(1.0, 4.0)), "конец сужен");
    }

    #[test]
    fn calligraphic_width_depends_on_direction() {
        let kind = BrushKind::Calligraphic { angle: 0.0, roundness: 0.1 };
        // Перо горизонтально: горизонтальный штрих тонкий, вертикальный — широкий.
        let horiz = outline(&line(100.0), 20.0, &kind, 0.05).bounding_box();
        let mut v = BezPath::new();
        v.move_to((0.0, 0.0));
        v.line_to((0.0, 100.0));
        let vert = outline(&v, 20.0, &kind, 0.05).bounding_box();
        assert!(horiz.height() < 2.5, "{horiz:?}");
        assert!(vert.width() > 19.0, "{vert:?}");
    }

    /// Все штампы обходятся в одну сторону: иначе NonZero оставляет полосы-дыры.
    #[test]
    fn all_stamps_have_same_orientation() {
        let mut path = BezPath::new();
        path.move_to((0.0, 0.0));
        path.curve_to((40.0, -60.0), (80.0, 60.0), (120.0, 0.0));
        for kind in [BrushKind::default_profile(), BrushKind::default_calligraphic()] {
            let out = outline(&path, 12.0, &kind, 0.05);
            let mut sub = BezPath::new();
            let mut areas = Vec::new();
            for el in out.elements() {
                if matches!(el, kurbo::PathEl::MoveTo(_)) && !sub.is_empty() {
                    areas.push(sub.area());
                    sub = BezPath::new();
                }
                sub.push(*el);
            }
            areas.push(sub.area());
            assert!(areas.iter().all(|&a| a >= -1e-9), "{kind:?}: {:?}", areas.iter().find(|&&a| a < 0.0));
        }
    }

    #[test]
    fn sharp_turn_has_no_holes() {
        let kind = BrushKind::Profile { taper_start: 0.0, taper_end: 0.0, taper_min: 1.0 };
        let mut p = BezPath::new();
        p.move_to((0.0, 0.0));
        p.line_to((50.0, 0.0));
        p.line_to((0.0, 4.0));
        let out = outline(&p, 10.0, &kind, 0.05);
        assert!(out.contains(Point::new(48.0, 2.0)));
        assert!(out.contains(Point::new(25.0, 2.0)));
    }

    fn sample(x: f64, pressure: f32) -> StrokeSample {
        StrokeSample { pos: Point::new(x, 0.0), pressure, t: 0.0 }
    }

    #[test]
    fn mouse_stroke_has_no_pressure_profile() {
        assert!(PressureProfile::from_samples(&[sample(0.0, 1.0), sample(10.0, 1.0)]).is_none());
    }

    #[test]
    fn pressure_scales_width_along_path() {
        let samples: Vec<_> = (0..=10).map(|i| sample(f64::from(i) * 10.0, if i < 5 { 0.2 } else { 1.0 })).collect();
        let profile = PressureProfile::from_samples(&samples).expect("есть нажим");
        assert!(profile.factor(0.0) < 0.3);
        assert!((profile.factor(1.0) - 1.0).abs() < 1e-9);
        let kind = BrushKind::Profile { taper_start: 0.0, taper_end: 0.0, taper_min: 1.0 };
        let out = outline_with_pressure(&line(100.0), 20.0, &kind, Some(&profile), 0.05);
        // Слабый нажим в начале — тонко, полный в конце — во всю ширину.
        assert!(!out.contains(Point::new(10.0, 5.0)), "у начала тонко");
        assert!(out.contains(Point::new(90.0, 9.0)), "в конце полная ширина");
    }

    #[test]
    fn stamps_are_spaced_along_path() {
        let s = stamps(&line(100.0), 25.0, Placement::default(), 0.05);
        let xs: Vec<f64> = s.iter().map(|s| s.center.x.round()).collect();
        assert_eq!(xs, vec![0.0, 25.0, 50.0, 75.0, 100.0]);
        let ts: Vec<f64> = s.iter().map(|s| s.t).collect();
        assert_eq!(ts, vec![0.0, 0.25, 0.5, 0.75, 1.0]);
        assert!(s.iter().all(|s| s.angle.abs() < 1e-9));
    }
}
