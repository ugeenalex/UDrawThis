//! Трансформация выделения: габариты, ручки рамки и готовые команды.

use kurbo::{Affine, Point, Rect, Shape, Vec2};
use ud_model::command::SetGeometries;
use ud_model::{Document, Geometry, Node, NodeId, Pose, Style};

/// Наибольший наклон, градусы: дальше фигура схлопывается в линию.
pub const MAX_SKEW: f64 = 80.0;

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

    /// Концы стороны, на которой стоит ручка (для ручек посередине сторон).
    #[must_use]
    pub const fn side_ends(self) -> [Self; 2] {
        if self.x == 0 {
            [Self { x: -1, y: self.y }, Self { x: 1, y: self.y }]
        } else {
            [Self { x: self.x, y: -1 }, Self { x: self.x, y: 1 }]
        }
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

/// Исходное состояние выделения: от него считается каждый шаг жеста.
#[derive(Clone, Debug, Default)]
pub struct Snapshot {
    /// Редактируемые фигуры: геометрия и стиль (текстуры едут с фигурой).
    shapes: Vec<(NodeId, Geometry, Style)>,
    /// Поворот и наклон этих фигур и групп выделения.
    poses: Vec<(NodeId, Pose)>,
    /// То же у выделения, как в панели.
    pub pose: Pose,
}

#[must_use]
pub fn snapshot(doc: &Document, ids: &[NodeId]) -> Snapshot {
    fn groups(doc: &Document, ids: &[NodeId], out: &mut Vec<NodeId>) {
        for &id in ids.iter().filter(|&&id| doc.node(id).is_some_and(Node::is_group)) {
            out.push(id);
            groups(doc, doc.children_of(Some(id)), out);
        }
    }
    let shapes: Vec<_> = doc
        .expand_shapes(ids)
        .iter()
        .filter(|&&id| doc.is_editable(id))
        .filter_map(|&id| doc.shape(id).map(|(g, s)| (id, g.clone(), s.clone())))
        .collect();
    let mut objects = Vec::new();
    groups(doc, ids, &mut objects);
    objects.retain(|&id| doc.is_editable(id));
    objects.extend(shapes.iter().map(|s| s.0));
    let poses = objects.into_iter().filter_map(|id| Some((id, doc.node(id)?.pose()))).collect();
    Snapshot { shapes, poses, pose: selection_pose(doc, ids) }
}

/// Команда, которая переводит снимок в преобразованное состояние вместе с их поворотом и наклоном:
/// через неё идут и мышь, и панель, и меню, поэтому поворот у них один.
#[must_use]
pub fn transform_snapshot(label: &'static str, from: &Snapshot, a: Affine) -> Option<SetGeometries> {
    (!from.shapes.is_empty()).then(|| {
        SetGeometries::new(
            label,
            from.shapes.iter().map(|(id, g, s)| (*id, g.transformed(a), s.clone().transformed(a))).collect(),
            from.poses.iter().map(|&(id, pose)| (id, pose.after(a))).collect(),
        )
    })
}

/// Поворот и наклон выделения для панели: у нескольких объектов — первого.
#[must_use]
pub fn selection_pose(doc: &Document, ids: &[NodeId]) -> Pose {
    ids.first().and_then(|&id| doc.node(id)).map_or_else(Pose::default, Node::pose)
}

/// Рамка выделения: прямоугольник в осях объекта, повёрнутый и наклонённый вместе с ним.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Frame {
    pub pose: Pose,
    /// В осях объекта: перевод в документ — [`Pose::basis`].
    pub rect: Rect,
}

impl Frame {
    /// Рамка фигур выделения в осях `pose`.
    fn around(doc: &Document, ids: &[NodeId], pose: Pose) -> Option<Self> {
        let own = pose.basis().inverse();
        let rect = doc
            .expand_shapes(ids)
            .iter()
            .filter(|&&id| doc.is_editable(id))
            .filter_map(|&id| doc.shape(id).map(|(g, _)| (own * g.to_bezpath()).bounding_box()))
            .reduce(|a, b| a.union(b))?;
        Some(Self { pose, rect })
    }

    /// Ручка рамки в документе.
    #[must_use]
    pub fn point(&self, dir: HandleDir) -> Point {
        self.pose.basis() * dir.point(self.rect)
    }

    /// Левый верхний угол рамки в документе — «Позиция» объекта.
    #[must_use]
    pub fn origin(&self) -> Point {
        self.pose.basis() * self.rect.origin()
    }

    /// Точка документа в осях объекта.
    #[must_use]
    pub fn local(&self, p: Point) -> Point {
        self.pose.basis().inverse() * p
    }

    /// Преобразование `a`, заданное в осях объекта, — для документа.
    #[must_use]
    pub fn in_doc(&self, a: Affine) -> Affine {
        self.pose.basis() * a * self.pose.basis().inverse()
    }

    /// Расстояние от стороны `side` до противоположной в осях объекта.
    #[must_use]
    pub fn span(&self, side: HandleDir) -> f64 {
        if side.x == 0 { self.rect.height() } else { self.rect.width() }
    }

    /// Углы рамки по кругу.
    #[must_use]
    pub fn corners(&self) -> [Point; 4] {
        [(-1, -1), (1, -1), (1, 1), (-1, 1)].map(|(x, y)| self.point(HandleDir { x, y }))
    }
}

/// Рамка выделения. У нескольких объектов с разным поворотом общих осей нет — рамка прямая.
#[must_use]
pub fn selection_frame(doc: &Document, ids: &[NodeId]) -> Option<Frame> {
    let pose = selection_pose(doc, ids);
    let same = |id: &NodeId| {
        let p = doc.node(*id).map_or_else(Pose::default, Node::pose);
        (p.angle - pose.angle).abs() < 1e-6 && (p.skew - pose.skew).abs() < 1e-6
    };
    Frame::around(doc, ids, if ids.iter().all(same) { pose } else { Pose::default() })
}

/// Центр поворота: середина выделения в осях (первого) объекта. Середина обычной рамки у
/// несимметричной фигуры сдвигается вместе с поворотом, и поворот туда и обратно уводил бы
/// её с места.
#[must_use]
pub fn rotation_center(doc: &Document, ids: &[NodeId]) -> Option<Point> {
    let frame = Frame::around(doc, ids, selection_pose(doc, ids))?;
    Some(frame.pose.basis() * frame.rect.center())
}

/// Поворот выделения на `degrees` вокруг [`rotation_center`].
#[must_use]
pub fn rotate_by(doc: &Document, ids: &[NodeId], degrees: f64) -> Option<SetGeometries> {
    let center = rotation_center(doc, ids)?.to_vec2();
    transform_snapshot("поворот", &snapshot(doc, ids), about(center, Affine::rotate(degrees.to_radians())))
}

/// Наклон выделения до `degrees` вокруг [`rotation_center`].
#[must_use]
pub fn skew_to(doc: &Document, ids: &[NodeId], degrees: f64) -> Option<SetGeometries> {
    let center = rotation_center(doc, ids)?.to_vec2();
    let was = selection_pose(doc, ids);
    let now = Pose { skew: degrees.clamp(-MAX_SKEW, MAX_SKEW), ..was };
    transform_snapshot("наклон", &snapshot(doc, ids), about(center, now.basis() * was.basis().inverse()))
}

/// Отражение выделения вокруг центра его габаритов: рамка остаётся на месте.
#[must_use]
pub fn mirror(doc: &Document, ids: &[NodeId], a: Affine) -> Option<SetGeometries> {
    let center = selection_bounds(doc, ids)?.center().to_vec2();
    transform_snapshot("отражение", &snapshot(doc, ids), about(center, a))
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
