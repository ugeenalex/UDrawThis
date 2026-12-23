//! Булева операция с точными кривыми на выходе.
//!
//! Где проходит граница результата, решает `i_overlay` на ломаных, но сами ломаные в результат
//! не попадают: для каждого ребра границы находится кривая исходной фигуры, из которой оно
//! получено, и в контур идёт её отрезок. Прямые грани остаются прямыми, узлы исходных фигур —
//! узлами, а на стыке двух фигур узел встаёт в точку пересечения их кривых.

use crate::boolean::{BoolOp, FillRule, OverlayRule};
use i_overlay::core::solver::Solver;
use i_overlay::float::overlay::{FloatOverlay, OverlayOptions};
use kurbo::{
    BezPath, CubicBez, ParamCurve, ParamCurveArclen, ParamCurveDeriv, PathEl, PathSeg, Point, Rect, Shape, Vec2,
};

/// Наибольшее отклонение ломаной от кривой; у мелких фигур оно меньше.
const MAX_TOLERANCE: f64 = 0.01;

/// Замкнутые контуры результата операции `op` над путями (снизу вверх, второе поле — заливка
/// по чётности). Каждый контур — замкнутая цепочка сегментов.
#[must_use]
pub fn boolean(paths: &[(&BezPath, bool)], op: BoolOp) -> Vec<Vec<CubicBez>> {
    let extent = paths.iter().map(|(p, _)| p.bounding_box()).reduce(|a, b| a.union(b)).unwrap_or(Rect::ZERO);
    let tolerance = (extent.width().max(extent.height()) * 1e-5).clamp(1e-5, MAX_TOLERANCE);
    let mut sources = Vec::new();
    let mut area: Option<Vec<Vec<Vec<[f64; 2]>>>> = None;
    for &(path, even_odd) in paths {
        let contours = flatten(path, tolerance, &mut sources);
        let own =
            overlay(&contours, &[], OverlayRule::Subject, if even_odd { FillRule::EvenOdd } else { FillRule::NonZero });
        area = Some(match area {
            None => own,
            Some(acc) => {
                let flat = |r: Vec<Vec<Vec<[f64; 2]>>>| r.into_iter().flatten().collect::<Vec<_>>();
                overlay(&flat(acc), &flat(own), op.rule(), FillRule::NonZero)
            }
        });
    }
    let tracer = Tracer { sources, tolerance };
    area.into_iter().flatten().flatten().filter_map(|contour| tracer.trace(&contour)).collect()
}

/// Контуры — одним путём.
#[must_use]
pub fn to_path(contours: &[Vec<CubicBez>]) -> BezPath {
    let mut path = BezPath::new();
    for contour in contours.iter().filter(|c| !c.is_empty()) {
        path.move_to(contour[0].p0);
        for c in contour {
            path.curve_to(c.p1, c.p2, c.p3);
        }
        path.close_path();
    }
    path
}

/// Операция, которая не выбрасывает вершины на прямых: по ним ребро находит свою кривую.
fn overlay(
    subject: &[Vec<[f64; 2]>],
    clip: &[Vec<[f64; 2]>],
    op: OverlayRule,
    fill: FillRule,
) -> Vec<Vec<Vec<[f64; 2]>>> {
    let mut options = OverlayOptions::default();
    options.preserve_input_collinear = true;
    options.preserve_output_collinear = true;
    FloatOverlay::with_subj_and_clip_custom(subject, clip, options, Solver::default()).overlay(op, fill)
}

/// Сегмент исходного пути и его ломаная.
struct Source {
    seg: PathSeg,
    points: Vec<Point>,
    bounds: Rect,
    length: f64,
}

impl Source {
    fn new(seg: PathSeg, tolerance: f64) -> Self {
        let steps = steps(&seg, tolerance);
        #[allow(clippy::cast_precision_loss)]
        let points: Vec<Point> = (0..=steps).map(|i| seg.eval(i as f64 / steps as f64)).collect();
        let bounds = points.iter().fold(Rect::from_points(points[0], points[0]), |r, &p| r.union_pt(p));
        let length = seg.arclen(tolerance);
        Self { seg, points, bounds, length }
    }

    /// Расстояние от точки до ломаной и параметр ближайшего места; из одинаково близких мест
    /// (кривая проходит через точку дважды) — ближайшее к `near`.
    fn locate(&self, p: Point, near: Option<f64>, slack: f64) -> (f64, f64) {
        #[allow(clippy::cast_precision_loss)]
        let steps = (self.points.len() - 1) as f64;
        let hits = self.points.windows(2).enumerate().map(|(i, w)| {
            let d = w[1] - w[0];
            let s = if d.hypot2() > 0.0 { ((p - w[0]).dot(d) / d.hypot2()).clamp(0.0, 1.0) } else { 0.0 };
            #[allow(clippy::cast_precision_loss)]
            let t = (i as f64 + s) / steps;
            (p.distance(w[0] + d * s), t)
        });
        let best = hits.clone().min_by(|a, b| a.0.total_cmp(&b.0)).unwrap_or((f64::INFINITY, 0.0));
        let Some(near) = near else { return best };
        hits.filter(|h| h.0 <= best.0 + slack)
            .min_by(|a, b| (a.1 - near).abs().total_cmp(&(b.1 - near).abs()))
            .unwrap_or(best)
    }
}

fn deriv(seg: &PathSeg, t: f64) -> Vec2 {
    match seg {
        PathSeg::Line(l) => l.p1 - l.p0,
        PathSeg::Quad(q) => q.deriv().eval(t).to_vec2(),
        PathSeg::Cubic(c) => c.deriv().eval(t).to_vec2(),
    }
}

/// На сколько равных по параметру отрезков делить кривую, чтобы уложиться в допуск.
fn steps(seg: &PathSeg, tolerance: f64) -> usize {
    let bend = match seg {
        PathSeg::Line(_) => return 1,
        PathSeg::Quad(q) => 2.0 * (q.p0.to_vec2() - q.p1.to_vec2() * 2.0 + q.p2.to_vec2()).hypot(),
        PathSeg::Cubic(c) => {
            let second = |a: Point, b: Point, c: Point| (a.to_vec2() - b.to_vec2() * 2.0 + c.to_vec2()).hypot();
            6.0 * second(c.p0, c.p1, c.p2).max(second(c.p1, c.p2, c.p3))
        }
    };
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let n = (bend / (8.0 * tolerance)).sqrt().ceil().clamp(1.0, 4096.0) as usize;
    n
}

/// Замкнутые ломаные подпутей; их сегменты дописываются в `sources`.
/// Незамкнутый подпуть замыкается прямой, как при заливке.
fn flatten(path: &BezPath, tolerance: f64, sources: &mut Vec<Source>) -> Vec<Vec<[f64; 2]>> {
    let mut contours = Vec::new();
    let mut closed = BezPath::new();
    let mut take = |sub: &mut BezPath| {
        sub.close_path();
        let mut contour: Vec<[f64; 2]> = Vec::new();
        for seg in std::mem::take(sub).segments() {
            // ручка нулевой длины с обеих сторон — это прямая
            let seg = match seg {
                PathSeg::Cubic(c) if c.p0 == c.p1 && c.p2 == c.p3 => PathSeg::Line(kurbo::Line::new(c.p0, c.p3)),
                other => other,
            };
            if seg.start() == seg.end() && matches!(seg, PathSeg::Line(_)) {
                continue;
            }
            let source = Source::new(seg, tolerance);
            contour.extend(source.points[1..].iter().map(|p| [p.x, p.y]));
            sources.push(source);
        }
        if contour.len() >= 3 {
            contours.push(contour);
        }
    };
    for el in path.elements() {
        match el {
            PathEl::MoveTo(_) if !closed.is_empty() => {
                take(&mut closed);
                closed.push(*el);
            }
            PathEl::ClosePath => {
                if !closed.is_empty() {
                    take(&mut closed);
                }
            }
            _ => closed.push(*el),
        }
    }
    if !closed.is_empty() {
        take(&mut closed);
    }
    contours
}

/// Отрезок исходной кривой в границе результата; `to < from` — в обратную сторону.
#[derive(Clone, Copy, Debug)]
struct Run {
    source: usize,
    from: f64,
    to: f64,
}

struct Tracer {
    sources: Vec<Source>,
    tolerance: f64,
}

impl Tracer {
    /// Насколько ребро результата может отойти от ломаной своей кривой: совпадающие края двух
    /// фигур разбиты на ломаные по-разному, и граница скачет с одной на другую.
    fn slack(&self) -> f64 {
        self.tolerance * 3.0
    }

    /// Контур ломаной → цепочка отрезков исходных кривых. `None` — контур тоньше допуска:
    /// такие остаются между почти совпадающими краями.
    fn trace(&self, contour: &[[f64; 2]]) -> Option<Vec<CubicBez>> {
        let points: Vec<Point> = contour.iter().map(|&[x, y]| Point::new(x, y)).collect();
        let next = |i: usize| points[(i + 1) % points.len()];
        let perimeter: f64 = (0..points.len()).map(|i| points[i].distance(next(i))).sum();
        let area: f64 = (0..points.len()).map(|i| points[i].to_vec2().cross(next(i).to_vec2())).sum::<f64>() / 2.0;
        if area.abs() <= perimeter * self.slack() / 2.0 {
            return None;
        }
        let mut runs: Vec<Run> = Vec::new();
        for (i, &point) in points.iter().enumerate() {
            if let Some(run) = self.edge(point, next(i), runs.last().map(|r| r.source)) {
                self.push(&mut runs, run);
            }
        }
        // обход мог начаться посреди кривой: её начало и конец — один отрезок
        if runs.len() > 1
            && let Some(last) = runs.pop()
        {
            let first = runs[0];
            let mut joined = vec![last];
            self.push(&mut joined, first);
            if joined.len() == 1 {
                runs[0] = joined[0];
            } else {
                runs.push(last);
            }
        }
        if runs.len() > 1 {
            let short = |r: &Run| (r.to - r.from).abs() * self.sources[r.source].length < self.slack();
            if !runs.iter().all(short) {
                runs.retain(|r| !short(r));
            }
        }
        self.fold_hairpins(&mut runs);
        let nodes: Vec<Point> =
            (0..runs.len()).map(|i| self.joint(&runs[(i + runs.len() - 1) % runs.len()], &runs[i])).collect();
        let mut out: Vec<CubicBez> = Vec::new();
        for (i, run) in runs.iter().enumerate() {
            let (a, b) = (nodes[i], nodes[(i + 1) % nodes.len()]);
            let piece = self.piece(run, a, b);
            match out.last_mut() {
                // прямые грани двух фигур на одной линии сливаются в одну
                Some(prev) if self.straight_on(prev, &piece) => *prev = line(prev.p0, b),
                _ => out.push(piece),
            }
        }
        if out.len() > 2 && self.straight_on(&out[out.len() - 1], &out[0]) {
            let last = out.pop().expect("не пусто");
            out[0] = line(last.p0, out[0].p3);
        }
        (!out.is_empty()).then_some(out)
    }

    /// Убирает шпильки: между почти совпадающими краями граница уходит по одному из них
    /// и возвращается по другому. Оставшийся отрезок начинается там, где началась шпилька.
    fn fold_hairpins(&self, runs: &mut Vec<Run>) {
        let mut i = 0;
        while runs.len() > 2 && i < runs.len() {
            let j = (i + 1) % runs.len();
            let (a, b) = (runs[i], runs[j]);
            // весь отрезок `r` лежит на отрезке `on`; ответ — где на нём дальний конец `at`
            let along = |r: &Run, on: &Run, at: f64| {
                let s = &self.sources[on.source];
                let curve = &self.sources[r.source].seg;
                let near = |t: f64| Some(s.locate(curve.eval(t), None, 0.0)).filter(|hit| hit.0 <= self.slack());
                let inside = |t: f64| on.from.min(on.to) <= t && t <= on.from.max(on.to);
                near(f64::midpoint(r.from, r.to)).filter(|hit| inside(hit.1))?;
                near(at).map(|hit| hit.1).filter(|&t| inside(t))
            };
            let dir = |r: &Run, t: f64| deriv(&self.sources[r.source].seg, t) * (r.to - r.from).signum();
            let turns = dir(&a, a.to).dot(dir(&b, b.from)) < 0.0;
            if turns && let Some(t) = along(&a, &b, a.from) {
                runs[j].from = t;
                runs.remove(i);
            } else if turns && let Some(t) = along(&b, &a, b.to) {
                runs[i].to = t;
                runs.remove(j);
            } else {
                i += 1;
                continue;
            }
            i = 0;
        }
    }

    /// Кривая, на которой лежит ребро: прежняя, если она подходит, иначе самая близкая.
    fn edge(&self, a: Point, b: Point, current: Option<usize>) -> Option<Run> {
        let mid = a.midpoint(b);
        let slack = self.slack();
        let off = |s: &Source| [a, mid, b].iter().map(|&p| s.locate(p, None, 0.0).0).fold(0.0, f64::max);
        let source = current.filter(|&i| off(&self.sources[i]) <= slack).or_else(|| {
            let around = Rect::from_points(a, b).inflate(slack, slack);
            let near = |(i, s): (usize, &Source)| s.bounds.inflate(slack, slack).overlaps(around).then(|| (i, off(s)));
            self.sources.iter().enumerate().filter_map(near).min_by(|x, y| x.1.total_cmp(&y.1)).map(|(i, _)| i)
        })?;
        let s = &self.sources[source];
        let (_, middle) = s.locate(mid, None, 0.0);
        let at = |p: Point| s.locate(p, Some(middle), self.tolerance * 0.1).1;
        Some(Run { source, from: self.snap(s, at(a)), to: self.snap(s, at(b)) })
    }

    /// Почти конец кривой — это её конец: узлы исходных фигур остаются на месте.
    fn snap(&self, s: &Source, t: f64) -> f64 {
        let p = s.seg.eval(t);
        if t < 0.5 && p.distance(s.seg.start()) < self.tolerance {
            0.0
        } else if t > 0.5 && p.distance(s.seg.end()) < self.tolerance {
            1.0
        } else {
            t
        }
    }

    /// Добавляет ребро: продолжает последний отрезок, если идёт дальше по той же кривой.
    fn push(&self, runs: &mut Vec<Run>, next: Run) {
        if let Some(last) = runs.last_mut().filter(|r| r.source == next.source) {
            let small = self.slack() / self.sources[next.source].length.max(1e-12);
            let (was, now) = (last.to - last.from, next.to - next.from);
            if (next.from - last.to).abs() <= small && (was * now >= 0.0 || was.abs() <= small || now.abs() <= small) {
                last.to = next.to;
                return;
            }
        }
        runs.push(next);
    }

    /// Узел между концом `a` и началом `b`.
    fn joint(&self, a: &Run, b: &Run) -> Point {
        let (sa, sb) = (&self.sources[a.source], &self.sources[b.source]);
        let (pa, pb) = (sa.seg.eval(a.to), sb.seg.eval(b.from));
        let end = |t: f64| t == 0.0 || t == 1.0;
        match (end(a.to), end(b.from)) {
            (true, _) => return pa,
            (_, true) => return pb,
            _ => {}
        }
        // точка пересечения кривых методом Ньютона от найденных на ломаных мест
        let (mut t, mut u) = (a.to, b.from);
        for _ in 0..12 {
            let gap = sb.seg.eval(u) - sa.seg.eval(t);
            let (da, db) = (deriv(&sa.seg, t), deriv(&sb.seg, u));
            let det = da.cross(db);
            if det.abs() < 1e-9 * da.hypot() * db.hypot() {
                break;
            }
            t = (t + gap.cross(db) / det).clamp(0.0, 1.0);
            u = (u + gap.cross(da) / det).clamp(0.0, 1.0);
        }
        let (qa, qb) = (sa.seg.eval(t), sb.seg.eval(u));
        let start = pa.midpoint(pb);
        if qa.distance(qb) < self.tolerance * 1e-2 && qa.distance(start) < self.tolerance * 100.0 { qa } else { start }
    }

    /// Отрезок кривой между узлами `a` и `b`.
    fn piece(&self, run: &Run, a: Point, b: Point) -> CubicBez {
        let s = &self.sources[run.source];
        if matches!(s.seg, PathSeg::Line(_)) {
            return line(a, b);
        }
        // концы — точно под узлами: параметр уточняется после пересечения кривых
        let at = |p: Point, t: f64| if t == 0.0 || t == 1.0 { t } else { nearest(&s.seg, p, t) };
        let (from, to) = (at(a, run.from), at(b, run.to));
        let (lo, hi) = (from.min(to), from.max(to));
        let mut c = s.seg.subsegment(lo..hi).to_cubic();
        if to < from {
            c = CubicBez::new(c.p3, c.p2, c.p1, c.p0);
        }
        CubicBez::new(a, c.p1 + (a - c.p0), c.p2 + (b - c.p3), b)
    }

    /// Обе прямые и вторая продолжает первую.
    fn straight_on(&self, a: &CubicBez, b: &CubicBez) -> bool {
        let is_line = |c: &CubicBez| c.p0 == c.p1 && c.p2 == c.p3;
        let (u, v) = (a.p3 - a.p0, b.p3 - b.p0);
        let whole = b.p3 - a.p0;
        is_line(a) && is_line(b) && u.dot(v) > 0.0 && (whole.cross(u) / whole.hypot().max(1e-12)).abs() < self.tolerance
    }
}

fn line(a: Point, b: Point) -> CubicBez {
    CubicBez::new(a, a, b, b)
}

/// Параметр точки `p` на кривой, начиная с `t`.
fn nearest(seg: &PathSeg, p: Point, mut t: f64) -> f64 {
    for _ in 0..6 {
        let d = deriv(seg, t);
        if d.hypot2() < 1e-18 {
            break;
        }
        t = (t + (p - seg.eval(t)).dot(d) / d.hypot2()).clamp(0.0, 1.0);
    }
    t
}

#[cfg(test)]
mod tests {
    use super::*;
    use kurbo::{Affine, Circle, RoundedRect};

    fn rect(x0: f64, y0: f64, x1: f64, y1: f64) -> BezPath {
        Rect::new(x0, y0, x1, y1).to_path(0.1)
    }

    fn is_line(c: &CubicBez) -> bool {
        c.p0 == c.p1 && c.p2 == c.p3
    }

    fn area(contours: &[Vec<CubicBez>]) -> f64 {
        use kurbo::ParamCurveArea;
        contours.iter().flatten().map(ParamCurveArea::signed_area).sum::<f64>().abs()
    }

    /// Контуры замкнуты без щелей.
    fn assert_closed(contours: &[Vec<CubicBez>]) {
        for c in contours {
            for (i, s) in c.iter().enumerate() {
                assert_eq!(s.p3, c[(i + 1) % c.len()].p0, "щель после сегмента {i}");
            }
        }
    }

    #[test]
    fn straight_edges_stay_straight_next_to_arcs() {
        // наклонная полоса со скруглённым концом, срезанная прямой: дуга касается прямых граней,
        // и подгонка кривых по ломаной скругляла и сами грани
        let bar = Affine::rotate(0.35) * RoundedRect::new(0.0, 0.0, 60.0, 300.0, 30.0).to_path(0.01);
        let cut = rect(-200.0, 150.0, 200.0, 400.0);
        let out = boolean(&[(&bar, false), (&cut, false)], BoolOp::Subtract);
        assert_closed(&out);
        assert_eq!(out.len(), 1);
        let lines: Vec<_> = out[0].iter().filter(|c| is_line(c)).collect();
        assert_eq!(lines.len(), 3, "две грани и срез: {:?}", out[0]);
        // узлы стоят и на срезе, и там, где дуга переходит в грань
        assert!(out[0].iter().filter(|c| (c.p0.y - 150.0).abs() < 1e-9).count() == 2);
        assert!(out[0].len() <= 7, "{} сегментов", out[0].len());
    }

    #[test]
    fn joints_lie_on_both_shapes() {
        let (a, b) = (Circle::new((0.0, 0.0), 50.0).to_path(0.01), Circle::new((60.0, 10.0), 40.0).to_path(1e-9));
        for op in BoolOp::ALL {
            let out = boolean(&[(&a, false), (&b, false)], op);
            assert_closed(&out);
            let joints = out
                .iter()
                .flatten()
                .filter(|c| {
                    let to = |center: (f64, f64), r: f64| (c.p0.distance(center.into()) - r).abs() < 0.02;
                    to((0.0, 0.0), 50.0) && to((60.0, 10.0), 40.0)
                })
                .count();
            assert!(joints >= 2, "{op:?}: {joints} узлов на пересечении");
        }
    }

    #[test]
    fn areas_add_up() {
        let a = Affine::rotate(0.3) * RoundedRect::new(-80.0, -40.0, 90.0, 70.0, 25.0).to_path(0.01);
        let b = Circle::new((40.0, 20.0), 60.0).to_path(0.01);
        let run = |op| area(&boolean(&[(&a, false), (&b, false)], op));
        let (sa, sb) = (a.area().abs(), b.area().abs());
        let (union, both, minus) = (run(BoolOp::Union), run(BoolOp::Intersect), run(BoolOp::Subtract));
        assert!((union + both - sa - sb).abs() < 0.05, "{union} + {both} != {sa} + {sb}");
        assert!((minus + both - sa).abs() < 0.05, "{minus} + {both} != {sa}");
    }

    #[test]
    fn cut_pieces_fit_back_together() {
        // куски, вырезанные друг из друга, имеют общий край: стык не оставляет щепок
        let a = Circle::new((0.0, 0.0), 50.0).to_path(0.01);
        let b = Circle::new((40.0, 5.0), 45.0).to_path(0.01);
        let left = to_path(&boolean(&[(&a, false), (&b, false)], BoolOp::Subtract));
        let whole = boolean(&[(&left, false), (&b, false)], BoolOp::Union);
        let want = boolean(&[(&a, false), (&b, false)], BoolOp::Union);
        assert_closed(&whole);
        assert_eq!(whole.len(), 1, "{whole:?}");
        assert!((area(&whole) - area(&want)).abs() < 0.05);
        assert!(whole[0].len() <= want[0].len() + 1, "{} против {}", whole[0].len(), want[0].len());
        assert!(boolean(&[(&left, false), (&b, false)], BoolOp::Intersect).is_empty());
    }

    #[test]
    fn squares_side_by_side_merge_without_extra_nodes() {
        let out =
            boolean(&[(&rect(0.0, 0.0, 10.0, 10.0), false), (&rect(10.0, 0.0, 20.0, 10.0), false)], BoolOp::Union);
        assert_closed(&out);
        assert_eq!((out.len(), out[0].len()), (1, 4), "{out:?}");
    }

    #[test]
    fn even_odd_and_open_paths() {
        // кольцо по чётности: внутренний квадрат — дыра
        let mut ring = rect(0.0, 0.0, 30.0, 30.0);
        ring.extend(rect(10.0, 10.0, 20.0, 20.0).elements().iter().copied());
        assert_eq!(boolean(&[(&ring, true)], BoolOp::Union).len(), 2);
        // незамкнутый путь замыкается прямой
        let open = BezPath::from_svg("M0 0 L10 0 L10 10").unwrap();
        let out = boolean(&[(&open, false)], BoolOp::Union);
        assert_eq!((out.len(), out[0].len()), (1, 3));
    }

    #[test]
    fn tiny_and_huge_shapes_keep_nodes() {
        for k in [0.01, 1.0, 100.0] {
            let scale = Affine::scale(k);
            let a = scale * RoundedRect::new(0.0, 0.0, 100.0, 40.0, 20.0).to_path(0.01);
            let b = scale * rect(50.0, -10.0, 200.0, 50.0);
            let out = boolean(&[(&a, false), (&b, false)], BoolOp::Subtract);
            assert_closed(&out);
            let lines = out[0].iter().filter(|c| is_line(c)).count();
            assert_eq!((out.len(), lines), (1, 3), "масштаб {k}: {out:?}");
        }
    }

    /// Случайные фигуры, в том числе результаты прошлых операций с общими краями: площадь
    /// совпадает с посчитанной по мелким ломаным, контуры замкнуты.
    #[test]
    fn random_shapes_match_polygons() {
        use crate::boolean::combine_paths;
        let mut seed = 7u64;
        let mut rnd = |lo: f64, hi: f64| {
            seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
            #[allow(clippy::cast_precision_loss)]
            let unit = (seed >> 33) as f64 / f64::from(u32::MAX >> 1);
            lo + unit * (hi - lo)
        };
        let mut last: Option<BezPath> = None;
        for case in 0..400 {
            let mut shape = |kind: i32| {
                let at = Affine::translate((rnd(-60.0, 60.0), rnd(-60.0, 60.0))) * Affine::rotate(rnd(0.0, 6.0));
                let (w, h) = (rnd(20.0, 90.0), rnd(20.0, 90.0));
                at * match kind % 4 {
                    0 => Rect::new(-w, -h, w, h).to_path(0.1),
                    1 => RoundedRect::new(-w, -h, w, h, w.min(h)).to_path(0.1),
                    2 => Affine::scale_non_uniform(w, h) * Circle::new((0.0, 0.0), 1.0).to_path(1e-3),
                    _ => {
                        let mut p = BezPath::new();
                        p.move_to((rnd(-90.0, 90.0), rnd(-90.0, 90.0)));
                        for _ in 0..4 {
                            let mut q = || Point::new(rnd(-90.0, 90.0), rnd(-90.0, 90.0));
                            p.curve_to(q(), q(), q());
                        }
                        p.close_path();
                        p
                    }
                }
            };
            let b = shape(case / 4);
            let a = match last.take() {
                Some(prev) if case % 3 != 0 => prev,
                _ => shape(case),
            };
            let op = BoolOp::ALL[usize::try_from(case % 4).unwrap()];
            let out = boolean(&[(&a, false), (&b, false)], op);
            assert_closed(&out);
            let polygons: f64 = combine_paths(&a, &b, [false; 2], op, 1e-3)
                .iter()
                .flatten()
                .map(|c| {
                    (0..c.len())
                        .map(|i| {
                            Vec2::from(<(f64, f64)>::from(c[i]))
                                .cross(Vec2::from(<(f64, f64)>::from(c[(i + 1) % c.len()])))
                        })
                        .sum::<f64>()
                        / 2.0
                })
                .sum();
            assert!((area(&out) - polygons.abs()).abs() < 1.0, "случай {case} {op:?}: {} != {polygons}", area(&out));
            // дальше режем сам результат и той же фигурой: края совпадают
            let path = to_path(&out);
            let again = boolean(&[(&path, false), (&b, false)], op);
            assert_closed(&again);
            let segments: usize = again.iter().map(Vec::len).sum();
            assert!(segments < 200, "случай {case}: {segments} сегментов");
            last = (!path.is_empty()).then_some(path);
        }
    }
}
