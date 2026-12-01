//! Поиск фигур под курсором и в рамке.

use kurbo::{BezPath, ParamCurveNearest, PathEl, Point, Rect, Shape};
use ud_model::{Document, NodeId};

/// Фигуры документа сверху вниз (порядок попадания курсором).
#[must_use]
pub fn shapes_top_down(doc: &Document) -> Vec<NodeId> {
    let mut out = Vec::new();
    for &layer in doc.layers() {
        doc.visit_shapes(layer, &mut |id, _| out.push(id));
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
    if !path.bounding_box().inflate(tol + stroke_half(style), tol + stroke_half(style)).contains(pos) {
        return false;
    }
    if style.fill.is_some() && closed_subpaths(&path).contains(pos) {
        return true;
    }
    let reach = stroke_half(style) + tol;
    distance_sq_to_path(&path, pos) <= reach * reach
}

fn stroke_half(style: &ud_model::Style) -> f64 {
    style.stroke.as_ref().map_or(0.0, |s| s.width * 0.5)
}

/// Верхняя редактируемая фигура под курсором.
#[must_use]
pub fn shape_at(doc: &Document, pos: Point, tol: f64) -> Option<NodeId> {
    shapes_top_down(doc).into_iter().find(|&id| doc.is_editable(id) && hits_shape(doc, id, pos, tol))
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
pub fn shape_at_interior(doc: &Document, pos: Point, tol: f64) -> Option<NodeId> {
    shapes_top_down(doc).into_iter().find(|&id| {
        doc.is_editable(id)
            && (doc.shape(id).is_some_and(|(g, _)| closed_subpaths(&g.to_bezpath()).contains(pos))
                || hits_shape(doc, id, pos, tol))
    })
}

/// Габариты фигуры с учётом обводки.
#[must_use]
pub fn shape_bounds(doc: &Document, id: NodeId) -> Option<Rect> {
    let (geometry, style) = doc.shape(id)?;
    let half = stroke_half(style);
    Some(geometry.to_bezpath().bounding_box().inflate(half, half))
}

/// Редактируемые фигуры, задетые рамкой.
#[must_use]
pub fn shapes_in_rect(doc: &Document, rect: Rect) -> Vec<NodeId> {
    let mut out: Vec<NodeId> = shapes_top_down(doc)
        .into_iter()
        .filter(|&id| doc.is_editable(id) && shape_bounds(doc, id).is_some_and(|b| b.intersect(rect).area() > 0.0))
        .collect();
    out.reverse();
    out
}
