//! Поиск фигур под курсором и в рамке.

use kurbo::{BezPath, ParamCurveNearest, PathEl, Point, Rect, Shape};
use ud_model::{Document, NodeId};

/// Фигуры документа сверху вниз (порядок попадания курсором). `scope` —
/// группа, в которую вошли двойным щелчком: остальные фигуры недоступны.
#[must_use]
pub fn shapes_top_down(doc: &Document, scope: Option<NodeId>) -> Vec<NodeId> {
    let mut out = Vec::new();
    match scope {
        Some(group) => doc.visit_shapes(group, &mut |id, _| out.push(id)),
        None => {
            for &layer in doc.layers() {
                doc.visit_shapes(layer, &mut |id, _| out.push(id));
            }
        }
    }
    out.reverse();
    out
}

/// Квадрат расстояния от точки до контура.
#[must_use]
pub fn distance_sq_to_path(path: &BezPath, pos: Point) -> f64 {
    path.segments().map(|seg| seg.nearest(pos, 1e-3).distance_sq).fold(f64::INFINITY, f64::min)
}

/// Попадает ли точка в фигуру: внутрь заливки или в обводку с допуском `tol`.
#[must_use]
pub fn hits_shape(doc: &Document, id: NodeId, pos: Point, tol: f64) -> bool {
    let Some((geometry, style)) = doc.shape(id) else { return false };
    let path = geometry.to_bezpath();
    let (inner, outer) = stroke_reach(style, &path);
    if !path.bounding_box().inflate(tol + outer, tol + outer).contains(pos) {
        return false;
    }
    let inside = closed_subpaths(&path).contains(pos);
    if inside && style.fill.is_some() {
        return true;
    }
    let reach = tol + if inside { inner } else { outer };
    distance_sq_to_path(&path, pos) <= reach * reach
}

/// Вылет обводки внутрь и наружу контура.
fn stroke_reach(style: &ud_model::Style, path: &BezPath) -> (f64, f64) {
    style.stroke.as_ref().map_or((0.0, 0.0), |s| s.reach(path))
}

/// Верхняя редактируемая фигура под курсором.
#[must_use]
pub fn shape_at(doc: &Document, scope: Option<NodeId>, pos: Point, tol: f64) -> Option<NodeId> {
    shapes_top_down(doc, scope)
        .into_iter()
        .find(|&id| doc.is_editable(id) && hits_shape(doc, id, pos, tol) && !masked_out(doc, id, pos))
}

/// Срезана ли точка фигуры маской: там фигуры не видно, и щелчок достаётся тому, что под ней.
fn masked_out(doc: &Document, id: NodeId, pos: Point) -> bool {
    let covers = |mask: NodeId| {
        let own = doc.children_of(Some(mask)).iter().filter(|&&c| doc.node(c).is_some_and(ud_model::Node::is_object));
        own.flat_map(|&c| doc.shapes_in(c)).any(|s| hits_shape(doc, s, pos, 0.0))
    };
    doc.masks_over(id).any(|mask| !covers(mask))
}

/// Каждый подпуть замкнут прямой — так заливается открытый контур при отрисовке.
/// `kurbo::Shape::contains` открытые подпути сам не замыкает.
#[must_use]
pub fn closed_subpaths(path: &BezPath) -> BezPath {
    let mut out = BezPath::new();
    let mut open = false;
    for el in path.elements() {
        match el {
            PathEl::MoveTo(_) if open => {
                out.close_path();
                out.push(*el);
            }
            PathEl::ClosePath => {
                out.close_path();
                open = false;
                continue;
            }
            _ => out.push(*el),
        }
        open = true;
    }
    if open {
        out.close_path();
    }
    out
}

/// Верхняя редактируемая фигура, внутри контура которой (замкнутого прямой,
/// если он открыт) или на обводке которой лежит точка — для инструмента «Заливка».
#[must_use]
pub fn shape_at_interior(doc: &Document, scope: Option<NodeId>, pos: Point, tol: f64) -> Option<NodeId> {
    shapes_top_down(doc, scope).into_iter().find(|&id| {
        doc.is_editable(id)
            && !masked_out(doc, id, pos)
            && (doc.shape(id).is_some_and(|(g, _)| closed_subpaths(&g.to_bezpath()).contains(pos))
                || hits_shape(doc, id, pos, tol))
    })
}

/// Габариты фигуры с учётом обводки.
#[must_use]
pub fn shape_bounds(doc: &Document, id: NodeId) -> Option<Rect> {
    let (geometry, style) = doc.shape(id)?;
    let path = geometry.to_bezpath();
    let (_, outer) = stroke_reach(style, &path);
    Some(path.bounding_box().inflate(outer, outer))
}

/// Габариты объекта (фигуры или группы) с учётом обводки.
#[must_use]
pub fn object_bounds(doc: &Document, id: NodeId) -> Option<Rect> {
    doc.shapes_in(id).into_iter().filter_map(|s| shape_bounds(doc, s)).reduce(|a, b| a.union(b))
}

/// Габариты геометрии объекта без толщины обводки, как у рамки выделения
/// (заблокированные фигуры тоже учитываются).
#[must_use]
pub fn geometry_bounds(doc: &Document, id: NodeId) -> Option<Rect> {
    doc.shapes_in(id)
        .into_iter()
        .filter_map(|s| doc.shape(s).map(|(g, _)| g.to_bezpath().bounding_box()))
        .reduce(|a, b| a.union(b))
}

/// Редактируемые фигуры, задетые рамкой.
#[must_use]
pub fn shapes_in_rect(doc: &Document, scope: Option<NodeId>, rect: Rect) -> Vec<NodeId> {
    let mut out: Vec<NodeId> = shapes_top_down(doc, scope)
        .into_iter()
        .filter(|&id| doc.is_editable(id) && shape_bounds(doc, id).is_some_and(|b| b.intersect(rect).area() > 0.0))
        .collect();
    out.reverse();
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use ud_model::command::{AddNode, SetMask};
    use ud_model::{Geometry, History, Node, Paint, Primitive, Rgba, Style};

    #[test]
    fn clicks_pass_through_what_the_mask_cuts_off() {
        let (mut doc, mut history) = (Document::default(), History::default());
        let mask = doc.layers()[0];
        let mut add = |node: Node, parent: NodeId| {
            let before = doc.children_of(Some(parent)).to_vec();
            history.execute(&mut doc, Box::new(AddNode::new("", node, Some(parent), None))).unwrap();
            *doc.children_of(Some(parent)).iter().find(|c| !before.contains(c)).unwrap()
        };
        let rect = |x1: f64| {
            let style = Style { fill: Some(Paint::Solid(Rgba::BLACK)), stroke: None, ..Style::default() };
            Node::shape("r", Geometry::Primitive(Primitive::rect(Rect::new(0.0, 0.0, x1, 50.0))), style)
        };
        let shape = add(rect(50.0), mask);
        let inner = add(Node::layer("внутри"), mask);
        let picture = add(rect(100.0), inner);
        let at = |doc: &Document, x: f64| shape_at(doc, None, Point::new(x, 25.0), 1.0);
        assert_eq!((at(&doc, 20.0), at(&doc, 80.0)), (Some(picture), Some(picture)));
        history.execute(&mut doc, Box::new(SetMask::new(mask, true))).unwrap();
        assert_eq!((at(&doc, 20.0), at(&doc, 80.0)), (Some(picture), None));
        assert_eq!(doc.shapes_in(mask), [shape, picture]);
        assert_eq!(doc.drawing_layers(), [mask, inner]);
    }
}
