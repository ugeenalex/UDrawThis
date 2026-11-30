use kurbo::{Affine, BezPath, Point, Rect, Shape, Vec2};
use serde::{Deserialize, Serialize};
use slotmap::{SlotMap, new_key_type};

use crate::style::{BlendMode, Rgba, Style};

new_key_type! {
    /// Стабильный ключ узла. Узлы не удаляются из арены, пока на них может сослаться история.
    pub struct NodeId;
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Canvas {
    pub width: u32,
    pub height: u32,
    pub background: Option<Rgba>,
}

impl Default for Canvas {
    fn default() -> Self {
        Self {
            width: 1024,
            height: 768,
            background: Some(Rgba::WHITE),
        }
    }
}

impl Canvas {
    pub fn rect(&self) -> Rect {
        Rect::new(0.0, 0.0, f64::from(self.width), f64::from(self.height))
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Node {
    pub name: String,
    /// `None` — слой верхнего уровня или узел, временно отсоединённый командой.
    pub parent: Option<NodeId>,
    pub visible: bool,
    pub locked: bool,
    pub opacity: f32,
    pub blend: BlendMode,
    pub transform: Affine,
    pub kind: NodeKind,
}

impl Node {
    fn with_kind(name: impl Into<String>, kind: NodeKind) -> Self {
        Self {
            name: name.into(),
            parent: None,
            visible: true,
            locked: false,
            opacity: 1.0,
            blend: BlendMode::Normal,
            transform: Affine::IDENTITY,
            kind,
        }
    }

    pub fn layer(name: impl Into<String>) -> Self {
        Self::with_kind(
            name,
            NodeKind::Layer {
                children: Vec::new(),
            },
        )
    }

    pub fn group(name: impl Into<String>) -> Self {
        Self::with_kind(
            name,
            NodeKind::Group {
                children: Vec::new(),
            },
        )
    }

    pub fn shape(name: impl Into<String>, geom: Geometry, style: Style) -> Self {
        Self::with_kind(name, NodeKind::Shape { geom, style })
    }

    pub fn children(&self) -> &[NodeId] {
        match &self.kind {
            NodeKind::Layer { children } | NodeKind::Group { children } => children,
            NodeKind::Shape { .. } => &[],
        }
    }

    fn children_mut(&mut self) -> Option<&mut Vec<NodeId>> {
        match &mut self.kind {
            NodeKind::Layer { children } | NodeKind::Group { children } => Some(children),
            NodeKind::Shape { .. } => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum NodeKind {
    Layer { children: Vec<NodeId> },
    Group { children: Vec<NodeId> },
    Shape { geom: Geometry, style: Style },
}

/// Сэмпл ввода от пера или мыши в координатах документа.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct StrokeSample {
    pub pos: Point,
    pub pressure: f32,
    /// Время от начала штриха, секунды.
    pub t: f32,
}

/// Геометрия хранится в редактируемой форме; `BezPath` для рендера вычисляется из неё.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum Geometry {
    Bezier(BezPath),
    /// Сырые сэмплы сохраняются, чтобы можно было переаппроксимировать штрих.
    Freehand {
        samples: Vec<StrokeSample>,
        fitted: BezPath,
    },
    Primitive(Primitive),
}

/// Живые примитивы: остаются параметрическими до превращения в путь.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub enum Primitive {
    Ellipse {
        rect: Rect,
    },
    Rect {
        rect: Rect,
        radius: f64,
    },
    /// Правильный многоугольник; треугольник — `sides: 3`.
    Polygon {
        center: Point,
        radius: f64,
        sides: u8,
    },
}

impl Geometry {
    const TOLERANCE: f64 = 0.05;

    pub fn to_path(&self) -> BezPath {
        match self {
            Self::Bezier(path) => path.clone(),
            Self::Freehand { fitted, .. } => fitted.clone(),
            Self::Primitive(p) => p.to_path(),
        }
    }

    pub fn bounds(&self) -> Rect {
        self.to_path().bounding_box()
    }

    pub(crate) fn tolerance() -> f64 {
        Self::TOLERANCE
    }
}

impl Primitive {
    pub fn to_path(&self) -> BezPath {
        let tol = Geometry::tolerance();
        match *self {
            Self::Ellipse { rect } => kurbo::Ellipse::from_rect(rect).to_path(tol),
            Self::Rect { rect, radius } if radius > 0.0 => {
                rect.to_rounded_rect(radius).to_path(tol)
            }
            Self::Rect { rect, .. } => rect.to_path(tol),
            Self::Polygon {
                center,
                radius,
                sides,
            } => {
                let n = sides.max(3);
                let mut path = BezPath::new();
                for i in 0..n {
                    // Первая вершина смотрит вверх (Y направлен вниз).
                    let angle = -std::f64::consts::FRAC_PI_2
                        + std::f64::consts::TAU * f64::from(i) / f64::from(n);
                    let p = center + Vec2::from_angle(angle) * radius;
                    if i == 0 {
                        path.move_to(p)
                    } else {
                        path.line_to(p)
                    }
                }
                path.close_path();
                path
            }
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Document {
    pub canvas: Canvas,
    pub nodes: SlotMap<NodeId, Node>,
    /// Слои верхнего уровня снизу вверх.
    pub root_layers: Vec<NodeId>,
    /// Растёт при каждом изменении; рендер-кэши сравнивают её с сохранённой.
    pub revision: u64,
}

impl Default for Document {
    fn default() -> Self {
        Self::new(Canvas::default())
    }
}

impl Document {
    /// Новый документ с одним пустым слоем.
    pub fn new(canvas: Canvas) -> Self {
        let mut doc = Self {
            canvas,
            nodes: SlotMap::with_key(),
            root_layers: Vec::new(),
            revision: 0,
        };
        let layer = doc.nodes.insert(Node::layer("Слой 1"));
        doc.root_layers.push(layer);
        doc
    }

    pub fn node(&self, id: NodeId) -> Option<&Node> {
        self.nodes.get(id)
    }

    pub fn node_mut(&mut self, id: NodeId) -> Option<&mut Node> {
        self.nodes.get_mut(id)
    }

    /// Список детей контейнера: слоя/группы или корня (`None`).
    pub fn children_of(&self, parent: Option<NodeId>) -> &[NodeId] {
        match parent {
            None => &self.root_layers,
            Some(id) => self.nodes.get(id).map_or(&[], Node::children),
        }
    }

    fn children_of_mut(&mut self, parent: Option<NodeId>) -> Option<&mut Vec<NodeId>> {
        match parent {
            None => Some(&mut self.root_layers),
            Some(id) => self.nodes.get_mut(id)?.children_mut(),
        }
    }

    /// Вставляет уже лежащий в арене узел в контейнер на позицию `index` (с обрезкой по длине).
    pub(crate) fn link(&mut self, id: NodeId, parent: Option<NodeId>, index: usize) -> bool {
        let Some(children) = self.children_of_mut(parent) else {
            return false;
        };
        let index = index.min(children.len());
        children.insert(index, id);
        if let Some(node) = self.nodes.get_mut(id) {
            node.parent = parent;
        }
        self.touch();
        true
    }

    /// Отсоединяет узел от контейнера, возвращая родителя и позицию для отката.
    pub(crate) fn unlink(&mut self, id: NodeId) -> Option<(Option<NodeId>, usize)> {
        let parent = self.nodes.get(id)?.parent;
        let children = self.children_of_mut(parent)?;
        let index = children.iter().position(|&c| c == id)?;
        children.remove(index);
        self.touch();
        Some((parent, index))
    }

    pub fn touch(&mut self) {
        self.revision += 1;
    }

    /// Обход видимого дерева в порядке отрисовки (снизу вверх, в глубину).
    pub fn walk(&self, mut visit: impl FnMut(NodeId, &Node, usize)) {
        fn go(
            doc: &Document,
            ids: &[NodeId],
            depth: usize,
            visit: &mut impl FnMut(NodeId, &Node, usize),
        ) {
            for &id in ids {
                if let Some(node) = doc.nodes.get(id) {
                    visit(id, node, depth);
                    go(doc, node.children(), depth + 1, visit);
                }
            }
        }
        go(self, &self.root_layers, 0, &mut visit);
    }

    /// Верхняя видимая незаблокированная фигура под точкой (для выделения).
    pub fn hit_test(&self, point: Point, tolerance: f64) -> Option<NodeId> {
        let mut hit = None;
        self.walk(|id, node, _| {
            if let NodeKind::Shape { geom, style } = &node.kind {
                let path = geom.to_path();
                let local = node.transform.inverse() * point;
                let inside = style.fill.is_some() && path.contains(local);
                let near_stroke = style.stroke.as_ref().is_some_and(|s| {
                    path.segments().any(|seg| {
                        let nearest = kurbo::ParamCurveNearest::nearest(&seg, local, 1e-3);
                        nearest.distance_sq.sqrt() <= s.width / 2.0 + tolerance
                    })
                });
                if node.visible && !node.locked && (inside || near_stroke) {
                    hit = Some(id);
                }
            }
        });
        hit
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn triangle_has_three_vertices_pointing_up() {
        let path = Primitive::Polygon {
            center: Point::new(0.0, 0.0),
            radius: 10.0,
            sides: 3,
        }
        .to_path();
        let bbox = path.bounding_box();
        assert!((bbox.y0 + 10.0).abs() < 1e-9, "вершина сверху");
        assert_eq!(path.elements().len(), 4);
    }
}
