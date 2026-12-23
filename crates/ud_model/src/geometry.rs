use crate::primitive::Primitive;
use kurbo::{Affine, BezPath, CubicBez, PathEl, Point, Vec2};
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
                node.kind =
                    if is_collinear(node.handle_in, node.handle_out) { NodeType::Smooth } else { NodeType::Corner };
            }
            nodes.push(node);
        }
        Self { nodes, closed: false }
    }

    /// Замкнутый контур из замкнутой цепочки сегментов (последний кончается в начале первого).
    #[must_use]
    pub fn closed_from_cubics(cubics: &[CubicBez]) -> Self {
        let mut out = Self::from_cubics(cubics);
        if out.nodes.len() > 1 {
            let last = out.nodes.pop().expect("узлов больше одного");
            let first = &mut out.nodes[0];
            first.handle_in = last.handle_in;
            first.kind =
                if is_collinear(first.handle_in, first.handle_out) { NodeType::Smooth } else { NodeType::Corner };
        }
        out.closed = true;
        out
    }

    /// Редактируемый контур из готовой кривой (первый подпуть).
    /// Квадратичные сегменты повышаются до кубических.
    #[must_use]
    pub fn from_bezpath(path: &BezPath) -> Self {
        let mut out = Self::default();
        let mut start = None;
        for el in path.elements() {
            match *el {
                PathEl::MoveTo(p) => {
                    if start.is_some() {
                        break;
                    }
                    start = Some(p);
                    out.nodes.push(BezierNode::corner(p));
                }
                PathEl::LineTo(p) => out.nodes.push(BezierNode::corner(p)),
                PathEl::QuadTo(c, p) => {
                    let from = out.nodes.last().map_or(p, |n| n.pos);
                    let c1 = from + (c - from) * (2.0 / 3.0);
                    let c2 = p + (c - p) * (2.0 / 3.0);
                    out.push_curve(c1, c2, p);
                }
                PathEl::CurveTo(c1, c2, p) => out.push_curve(c1, c2, p),
                PathEl::ClosePath => {
                    out.closed = true;
                    // Замыкающий узел совпадает с первым — сливаем их.
                    if out.nodes.len() > 1
                        && let (Some(first), Some(last)) = (out.nodes.first().copied(), out.nodes.last().copied())
                        && first.pos.distance(last.pos) < 1e-6
                    {
                        out.nodes.pop();
                        out.nodes[0].handle_in = last.handle_in;
                    }
                }
            }
        }
        out.update_kinds();
        out
    }

    fn push_curve(&mut self, c1: Point, c2: Point, p: Point) {
        if let Some(last) = self.nodes.last_mut() {
            last.handle_out = c1 - last.pos;
        }
        let mut node = BezierNode::corner(p);
        node.handle_in = c2 - p;
        self.nodes.push(node);
    }

    /// Узлы с противоположными ручками становятся гладкими.
    fn update_kinds(&mut self) {
        for node in &mut self.nodes {
            node.kind = if is_collinear(node.handle_in, node.handle_out) { NodeType::Smooth } else { NodeType::Corner };
        }
    }

    pub fn translate(&mut self, delta: Vec2) {
        self.nodes.iter_mut().for_each(|n| n.pos += delta);
    }

    /// Аффинное преобразование: ручки — векторы, на них действует только линейная часть.
    pub fn transform(&mut self, a: Affine) {
        let linear = linear_part(a);
        for n in &mut self.nodes {
            n.pos = a * n.pos;
            n.handle_in = (linear * n.handle_in.to_point()).to_vec2();
            n.handle_out = (linear * n.handle_out.to_point()).to_vec2();
        }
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

/// Угол в пределах −180..=180°, без хвостов вычислений.
fn normalized(degrees: f64) -> f64 {
    let a = (degrees * 1e8).round() / 1e8;
    let a = a - 360.0 * (a / 360.0).round();
    if a == 0.0 { 0.0 } else { a }
}

/// Положение собственных осей объекта: поворот и наклон, градусы. Сама геометрия хранится уже
/// преобразованной; по осям строятся рамка и её размер.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Pose {
    /// По часовой, −180..=180.
    pub angle: f64,
    /// Наклон вбок, как у курсива: плюс — верх уходит вправо.
    pub skew: f64,
}

impl Pose {
    /// Из осей объекта в документ (без сдвига и масштаба).
    #[must_use]
    pub fn basis(self) -> Affine {
        Affine::rotate(self.angle.to_radians()) * Affine::new([1.0, 0.0, -self.skew.to_radians().tan(), 1.0, 0.0, 0.0])
    }

    /// Оси после преобразования `a`: любое раскладывается на масштаб, наклон и поворот.
    /// Отражение меняет знаки углов, масштаб вдоль собственных осей их не трогает.
    #[must_use]
    pub fn after(self, a: Affine) -> Self {
        let [ux, uy, vx, vy, _, _] = (linear_part(a) * self.basis()).as_coeffs();
        let (u, v) = (Vec2::new(ux, uy), Vec2::new(vx, vy));
        let (len, det) = (u.hypot(), u.cross(v));
        if len < 1e-12 || det.abs() < 1e-12 * len {
            return self;
        }
        let skew = normalized(-(u.dot(v) / det).atan().to_degrees());
        let angle = u.angle().to_degrees();
        // ось X отражённого объекта смотрит в обе стороны: берётся та, что ближе к −угол
        let [one, two] = [normalized(angle), normalized(angle + 180.0)];
        let mirrored = det < 0.0 && normalized(two + self.angle).abs() < normalized(one + self.angle).abs();
        Self { angle: if mirrored { two } else { one }, skew }
    }
}

/// Матрица без сдвига.
fn linear_part(a: Affine) -> Affine {
    let [m0, m1, m2, m3, _, _] = a.as_coeffs();
    Affine::new([m0, m1, m2, m3, 0.0, 0.0])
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

/// Равномерный кубический B-сплайн по контрольным точкам.
/// Открытый сплайн проходит через крайние точки (они повторяются трижды).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct BSpline {
    pub ctrl: Vec<Point>,
    pub closed: bool,
}

impl BSpline {
    /// Точки с учётом закрепления концов или замыкания.
    fn padded(&self) -> Vec<Point> {
        let n = self.ctrl.len();
        if self.closed && n >= 3 {
            let mut pts = self.ctrl.clone();
            pts.extend_from_slice(&self.ctrl[..3]);
            pts
        } else {
            let (first, last) = (self.ctrl[0], self.ctrl[n - 1]);
            let mut pts = vec![first, first];
            pts.extend_from_slice(&self.ctrl);
            pts.extend([last, last]);
            pts
        }
    }

    /// Кусочно-кубическая Безье: каждый участок из четырёх соседних точек
    /// переводится матрицей перехода B-сплайн → Безье.
    #[must_use]
    pub fn to_cubics(&self) -> Vec<CubicBez> {
        if self.ctrl.len() < 2 {
            return Vec::new();
        }
        let pts = self.padded();
        pts.windows(4)
            .map(|w| {
                let [p0, p1, p2, p3] = [w[0].to_vec2(), w[1].to_vec2(), w[2].to_vec2(), w[3].to_vec2()];
                CubicBez::new(
                    ((p0 + p1 * 4.0 + p2) / 6.0).to_point(),
                    ((p1 * 2.0 + p2) / 3.0).to_point(),
                    ((p1 + p2 * 2.0) / 3.0).to_point(),
                    ((p1 + p2 * 4.0 + p3) / 6.0).to_point(),
                )
            })
            .collect()
    }

    #[must_use]
    pub fn to_bezpath(&self) -> BezPath {
        let mut path = BezPath::new();
        let cubics = self.to_cubics();
        let Some(first) = cubics.first() else {
            return path;
        };
        path.move_to(first.p0);
        for c in &cubics {
            path.curve_to(c.p1, c.p2, c.p3);
        }
        if self.closed {
            path.close_path();
        }
        path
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
    BSpline(BSpline),
    /// Составной контур (результат булевой операции): несколько замкнутых
    /// контуров, дыры задаёт правило заливки. Узлы не редактируются.
    Compound(Vec<BezierPath>),
}

impl Geometry {
    /// Контур, который рисуется и экспортируется.
    #[must_use]
    pub fn to_bezpath(&self) -> BezPath {
        match self {
            Self::Bezier(path) | Self::Freehand { fitted: path, .. } => path.to_bezpath(),
            Self::Primitive(p) => p.to_bezpath(),
            Self::BSpline(s) => s.to_bezpath(),
            Self::Compound(paths) => {
                let mut out = BezPath::new();
                for p in paths {
                    out.extend(p.to_bezpath());
                }
                out
            }
        }
    }

    /// Сдвиг без потери вида геометрии.
    pub fn translate(&mut self, delta: Vec2) {
        match self {
            Self::Bezier(path) => path.translate(delta),
            Self::Freehand { samples, fitted, .. } => {
                fitted.translate(delta);
                samples.iter_mut().for_each(|s| s.pos += delta);
            }
            Self::Primitive(p) => p.translate(delta),
            Self::BSpline(s) => s.ctrl.iter_mut().for_each(|p| *p += delta),
            Self::Compound(paths) => paths.iter_mut().for_each(|p| p.translate(delta)),
        }
    }

    /// Угол, под которым нарисована фигура, — для файлов, где он не записан: наклон
    /// прямоугольной фигуры (все прямые грани под прямым углом), поворот многоугольника.
    #[must_use]
    pub fn guess_angle(&self) -> f64 {
        if let Self::Primitive(Primitive::Polygon { rotation, .. }) = self {
            return normalized(rotation.to_degrees());
        }
        let path = self.to_bezpath();
        let mut sides: Vec<Vec2> = path
            .segments()
            .filter_map(|s| if let kurbo::PathSeg::Line(l) = s { Some(l.p1 - l.p0) } else { None })
            .filter(|v| v.hypot() > 1e-6)
            .collect();
        sides.sort_by(|a, b| b.hypot2().total_cmp(&a.hypot2()));
        // наклон стороны относительно ближайшей оси
        let tilt = |v: Vec2| {
            let a = v.angle().to_degrees();
            a - 90.0 * (a / 90.0).round()
        };
        let Some(&longest) = sides.first().filter(|_| sides.len() >= 4) else { return 0.0 };
        let square = sides.iter().all(|&s| {
            let off = tilt(s) - tilt(longest);
            (off - 90.0 * (off / 90.0).round()).abs() < 0.05
        });
        if square { normalized(tilt(longest)) } else { 0.0 }
    }

    /// Аффинное преобразование (масштаб, поворот, отражение).
    /// Примитив остаётся параметрическим, пока это возможно без искажения:
    /// эллипс и прямоугольник — при масштабе по осям, многоугольник — при
    /// подобии (поворот, равномерный масштаб, отражение); иначе он становится контуром Безье.
    #[must_use]
    pub fn transformed(&self, a: Affine) -> Self {
        let mut out = match self {
            Self::Primitive(p) => match p.transformed(a) {
                Some(p) => return Self::Primitive(p),
                None => self.to_editable(),
            },
            other => other.clone(),
        };
        match &mut out {
            Self::Bezier(path) => path.transform(a),
            Self::Freehand { samples, fitted, .. } => {
                fitted.transform(a);
                samples.iter_mut().for_each(|s| s.pos = a * s.pos);
            }
            Self::BSpline(s) => s.ctrl.iter_mut().for_each(|p| *p = a * *p),
            Self::Compound(paths) => paths.iter_mut().for_each(|p| p.transform(a)),
            Self::Primitive(_) => unreachable!("примитив обработан выше"),
        }
        out
    }

    /// Можно ли править узлы напрямую. Остальные виды при правке узлов
    /// превращаются в контур Безье ([`Self::to_editable`]).
    #[must_use]
    pub const fn is_node_editable(&self) -> bool {
        matches!(self, Self::Bezier(_) | Self::BSpline(_))
    }

    /// Геометрия для редактора точек: B-сплайн и Безье как есть,
    /// штрих карандаша и примитив — контуром Безье, составной контур не меняется.
    #[must_use]
    pub fn to_editable(&self) -> Self {
        match self {
            Self::Bezier(_) | Self::BSpline(_) | Self::Compound(_) => self.clone(),
            Self::Freehand { fitted, .. } => Self::Bezier(fitted.clone()),
            Self::Primitive(p) => {
                // kurbo не всегда закрывает путь эллипса — примитив замкнут по определению.
                let mut path = p.to_bezpath();
                if !matches!(path.elements().last(), Some(PathEl::ClosePath)) {
                    path.close_path();
                }
                Self::Bezier(BezierPath::from_bezpath(&path))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use kurbo::{PathEl, Rect, Shape};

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
    fn bspline_open_interpolates_ends_and_is_continuous() {
        let s = BSpline {
            ctrl: vec![Point::new(0.0, 0.0), Point::new(10.0, 20.0), Point::new(30.0, 20.0), Point::new(40.0, 0.0)],
            closed: false,
        };
        let cubics = s.to_cubics();
        assert_eq!(cubics.first().unwrap().p0, Point::new(0.0, 0.0));
        assert!((cubics.last().unwrap().p3 - Point::new(40.0, 0.0)).hypot() < 1e-9);
        assert!(cubics.windows(2).all(|w| (w[0].p3 - w[1].p0).hypot() < 1e-9));
    }

    #[test]
    fn bspline_closed_has_one_segment_per_point() {
        let s = BSpline { ctrl: vec![Point::ZERO, Point::new(10.0, 0.0), Point::new(5.0, 10.0)], closed: true };
        let c = s.to_cubics();
        assert_eq!(c.len(), 3);
        assert!((c[0].p0 - c[2].p3).hypot() < 1e-9);
    }

    #[test]
    fn bezpath_roundtrip_through_editable_path() {
        let ellipse = Primitive::Ellipse { rect: Rect::new(0.0, 0.0, 20.0, 10.0) };
        let Geometry::Bezier(editable) = Geometry::Primitive(ellipse.clone()).to_editable() else { panic!() };
        assert!(editable.closed);
        assert_eq!(editable.nodes.len(), 4);
        assert!(editable.nodes.iter().all(|n| n.kind == NodeType::Smooth));
        let a = ellipse.to_bezpath().bounding_box();
        let b = editable.to_bezpath().bounding_box();
        assert!((a.x0 - b.x0).abs() < 1e-6 && (a.y1 - b.y1).abs() < 1e-6);
    }

    #[test]
    fn transform_keeps_primitive_when_possible() {
        let ellipse = Geometry::Primitive(Primitive::Ellipse { rect: Rect::new(0.0, 0.0, 10.0, 10.0) });
        let scaled = ellipse.transformed(Affine::scale_non_uniform(2.0, 3.0));
        assert_eq!(scaled, Geometry::Primitive(Primitive::Ellipse { rect: Rect::new(0.0, 0.0, 20.0, 30.0) }));
        let rotated = ellipse.transformed(Affine::rotate(0.5));
        assert!(matches!(rotated, Geometry::Bezier(_)));
        let a = ellipse.to_bezpath().bounding_box().center();
        let b = rotated.to_bezpath().bounding_box().center();
        assert!((Affine::rotate(0.5) * a - b).hypot() < 1e-6);
    }

    #[test]
    fn transform_moves_handles_linearly() {
        let path = BezierPath {
            nodes: vec![
                BezierNode::smooth(Point::new(10.0, 0.0), Vec2::new(5.0, 0.0)),
                BezierNode::corner(Point::ZERO),
            ],
            closed: false,
        };
        let a = Affine::translate((100.0, 0.0)) * Affine::scale(2.0);
        let Geometry::Bezier(out) = Geometry::Bezier(path).transformed(a) else { panic!() };
        assert_eq!(out.nodes[0].pos, Point::new(120.0, 0.0));
        assert_eq!(out.nodes[0].handle_out, Vec2::new(10.0, 0.0));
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

    #[test]
    fn angle_follows_turns_mirrors_and_scale() {
        let turn = |d: f64| Affine::rotate(d.to_radians());
        let turned = |angle: f64, a: Affine| {
            let pose = Pose { angle, skew: 0.0 }.after(a);
            assert_eq!(pose.skew, 0.0);
            pose.angle
        };
        assert_eq!(turned(0.0, turn(14.0)), 14.0);
        assert_eq!(turned(170.0, turn(20.0)), -170.0);
        assert_eq!(turned(14.0, turn(-14.0)), 0.0);
        for flip in [Affine::FLIP_X, Affine::FLIP_Y] {
            assert_eq!((turned(0.0, flip), turned(30.0, flip), turned(-120.0, flip)), (0.0, -30.0, 120.0));
        }
        assert_eq!(turned(0.0, Affine::scale_non_uniform(3.0, 0.5)), 0.0);
        assert_eq!(turned(25.0, Affine::translate((5.0, 7.0)) * Affine::scale(2.0)), 25.0);
    }

    #[test]
    fn skew_survives_turns_and_own_axis_scale() {
        let lean = Pose { angle: 0.0, skew: 20.0 };
        assert!((lean.basis() * Point::new(0.0, -10.0)).x > 0.0, "верх уходит вправо");
        assert_eq!(Pose::default().after(lean.basis()), lean);
        let turned = lean.after(Affine::rotate(0.5_f64.to_radians()));
        assert_eq!(turned, Pose { angle: 0.5, skew: 20.0 });
        // растягивание вдоль собственных осей
        let own = turned.basis() * Affine::scale_non_uniform(3.0, 0.4) * turned.basis().inverse();
        assert_eq!(turned.after(own), turned);
        assert_eq!(turned.after(Affine::FLIP_X), Pose { angle: -0.5, skew: -20.0 });
    }

    #[test]
    fn angle_of_old_shapes_is_guessed_by_their_sides() {
        let bar = |d: f64| {
            let rect = Geometry::Primitive(Primitive::rect(kurbo::Rect::new(0.0, 0.0, 40.0, 790.0)));
            rect.transformed(Affine::rotate(d.to_radians())).guess_angle()
        };
        assert_eq!((bar(0.0), bar(20.0), bar(-14.0)), (0.0, 20.0, -14.0));
        let triangle = BezierPath::from_bezpath(&BezPath::from_svg("M0 0 L10 3 L4 9 Z").unwrap());
        assert_eq!(Geometry::Bezier(triangle).guess_angle(), 0.0);
    }
}
