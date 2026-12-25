//! «Обработка контуров»: булева операция над выделенными фигурами заменяет
//! их одной новой фигурой. Как в Illustrator, результат берёт оформление
//! верхней фигуры, а при вычитании — нижней (из неё и вычитают).

use kurbo::BezPath;
use ud_geom::boolean::{fit_region, region};
use ud_geom::{BoolOp, boolean};
use ud_model::command::{AddNode, RemoveNode};
use ud_model::{BezierPath, Command, Document, FillRule, Geometry, Node, NodeId};
use ud_scene::StrokeArea;

/// Допуск сплющивания и подгонки кривых для мазков кисти, в единицах документа.
const FLATTEN_TOLERANCE: f64 = 0.05;
const FIT_TOLERANCE: f64 = 0.1;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PathfinderError {
    /// Нужно минимум две редактируемые фигуры.
    NeedTwoShapes,
    /// Фигуры не пересекаются (для пересечения) или вычитание съело всё.
    EmptyResult,
}

/// Редактируемые фигуры выделения в порядке отрисовки, снизу вверх.
pub(crate) fn paint_order(doc: &Document, selection: &[NodeId]) -> Vec<NodeId> {
    let selected = doc.expand_shapes(selection);
    let mut out = Vec::new();
    for &layer in doc.layers() {
        doc.visit_shapes(layer, &mut |id, _| {
            if selected.contains(&id) && doc.is_editable(id) {
                out.push(id);
            }
        });
    }
    out
}

/// Команды операции: новая фигура над исходной, затем удаление всех исходных.
pub fn pathfinder(doc: &Document, selection: &[NodeId], op: BoolOp) -> Result<Vec<Box<dyn Command>>, PathfinderError> {
    let shapes = paint_order(doc, selection);
    if shapes.len() < 2 {
        return Err(PathfinderError::NeedTwoShapes);
    }
    let paths: Vec<(BezPath, bool)> = shapes
        .iter()
        .filter_map(|&id| doc.shape(id))
        .map(|(g, s)| (g.to_bezpath(), s.fill_rule == FillRule::EvenOdd))
        .collect();
    let paths: Vec<(&BezPath, bool)> = paths.iter().map(|(p, even_odd)| (p, *even_odd)).collect();
    let mut contours: Vec<BezierPath> = boolean(&paths, op).iter().map(|c| BezierPath::closed_from_cubics(c)).collect();
    if contours.is_empty() {
        return Err(PathfinderError::EmptyResult);
    }

    let source = if op == BoolOp::Subtract { shapes[0] } else { shapes[shapes.len() - 1] };
    let (_, style) = doc.shape(source).ok_or(PathfinderError::NeedTwoShapes)?;
    let mut style = style.clone();
    let geometry = if contours.len() == 1 {
        Geometry::Bezier(contours.pop().expect("один контур"))
    } else {
        // Дыры у i_overlay обходятся в другую сторону, но чётность надёжнее при любых данных.
        style.fill_rule = FillRule::EvenOdd;
        Geometry::Compound(contours)
    };
    let (name, opacity) = doc.node(source).map_or_else(|| (String::new(), 1.0), |n| (n.name.clone(), n.opacity));
    // одинаково повёрнутые фигуры и дают повёрнутый результат
    let pose_of = |id: NodeId| doc.node(id).map_or_else(Default::default, Node::pose);
    let pose = pose_of(source);
    let pose = if shapes.iter().all(|&id| pose_of(id) == pose) { pose } else { Default::default() };
    let (parent, index) = doc.position_of(source).ok_or(PathfinderError::NeedTwoShapes)?;
    let mut commands: Vec<Box<dyn Command>> = vec![Box::new(AddNode::new(
        label(op),
        Node::shape(name, geometry, style).with_pose(pose).with_opacity(opacity),
        parent,
        Some(index + 1),
    ))];
    commands.extend(shapes.into_iter().map(|id| Box::new(RemoveNode::new(id)) as Box<dyn Command>));
    Ok(commands)
}

/// Мазок кисти — ломаная из сотен коротких граней: его контур проще заново подогнать кривыми,
/// чем делать узел из каждой.
fn is_brush_outline(area: &BezPath) -> bool {
    area.elements().len() > 200 && area.segments().all(|s| matches!(s, kurbo::PathSeg::Line(_)))
}

/// Область обводки — чистые замкнутые контуры без самопересечений. Несколько контуров
/// (с дырками) — составной контур с чётностью.
#[must_use]
pub fn clean_area(area: &StrokeArea) -> Option<(Geometry, FillRule)> {
    let curves = if is_brush_outline(&area.band) {
        fit_region(&region(&area.outline(), false, FLATTEN_TOLERANCE), FIT_TOLERANCE)
    } else {
        // объединение с собой: стыки и петли обводки сводятся по ненулевому правилу
        let band = boolean(&[(&area.band, false)], BoolOp::Union);
        match area.clip() {
            None => band,
            Some((shape, even_odd, op)) => boolean(&[(&ud_geom::to_path(&band), false), (shape, even_odd)], op),
        }
    };
    let mut contours: Vec<BezierPath> = curves.iter().map(|c| BezierPath::closed_from_cubics(c)).collect();
    match contours.len() {
        0 => None,
        1 => Some((Geometry::Bezier(contours.pop().expect("один контур")), FillRule::NonZero)),
        _ => Some((Geometry::Compound(contours), FillRule::EvenOdd)),
    }
}

/// Подпись шага истории.
#[must_use]
pub const fn label(op: BoolOp) -> &'static str {
    match op {
        BoolOp::Union => "объединение",
        BoolOp::Subtract => "вычитание",
        BoolOp::Intersect => "пересечение",
        BoolOp::Exclude => "исключение",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use kurbo::{Rect, Shape};
    use ud_model::{History, Paint, Primitive, Rgba, StrokeAlign, Style};

    fn add_rect(doc: &mut Document, history: &mut History, rect: Rect, color: Rgba) -> NodeId {
        let layer = doc.layers()[0];
        let style = Style { fill: Some(Paint::Solid(color)), stroke: None, ..Style::default() };
        let node = Node::shape("r", Geometry::Primitive(Primitive::rect(rect)), style);
        history.execute(doc, Box::new(AddNode::new("", node, Some(layer), None))).unwrap();
        *doc.children_of(Some(layer)).last().unwrap()
    }

    #[test]
    fn clean_area_of_closed_stroke_has_a_hole() {
        // обводка квадрата 100×100 толщиной 10: кольцо — внешний контур и дырка
        let square = Rect::new(0.0, 0.0, 100.0, 100.0).to_path(0.1);
        let area = kurbo::stroke(square.iter(), &kurbo::Stroke::new(10.0), &kurbo::StrokeOpts::default(), 0.01);
        let (geometry, rule) =
            clean_area(&StrokeArea { band: area, shape: square, rule: FillRule::NonZero, align: StrokeAlign::Center })
                .unwrap();
        assert_eq!(rule, FillRule::EvenOdd);
        let Geometry::Compound(paths) = &geometry else { panic!("кольцо") };
        assert_eq!(paths.len(), 2);
        let b = geometry.to_bezpath().bounding_box();
        assert!((b.x0 + 5.0).abs() < 0.5 && (b.x1 - 105.0).abs() < 0.5, "{b:?}");
    }

    #[test]
    fn subtract_keeps_bottom_style_and_makes_hole() {
        let mut doc = Document::default();
        let mut history = History::default();
        let red = Rgba::new(1.0, 0.0, 0.0, 1.0);
        let a = add_rect(&mut doc, &mut history, Rect::new(0.0, 0.0, 100.0, 100.0), red);
        let b = add_rect(&mut doc, &mut history, Rect::new(25.0, 25.0, 75.0, 75.0), Rgba::BLACK);
        let commands = pathfinder(&doc, &[b, a], BoolOp::Subtract).unwrap();
        history.execute_all(&mut doc, commands, None).unwrap();
        let layer = doc.layers()[0];
        let [result] = doc.children_of(Some(layer)) else { panic!("одна фигура") };
        let (geometry, style) = doc.shape(*result).unwrap();
        assert_eq!(style.fill, Some(Paint::Solid(red)));
        assert_eq!(style.fill_rule, FillRule::EvenOdd);
        let Geometry::Compound(paths) = geometry else { panic!("составной контур") };
        assert_eq!(paths.len(), 2);
        assert!((geometry.to_bezpath().bounding_box().width() - 100.0).abs() < 1e-6);
        // Один шаг отмены возвращает обе фигуры.
        history.undo(&mut doc).unwrap();
        assert_eq!(doc.children_of(Some(layer)), &[a, b]);
    }

    #[test]
    fn union_is_single_contour_and_disjoint_intersection_fails() {
        let mut doc = Document::default();
        let mut history = History::default();
        let a = add_rect(&mut doc, &mut history, Rect::new(0.0, 0.0, 10.0, 10.0), Rgba::BLACK);
        let b = add_rect(&mut doc, &mut history, Rect::new(5.0, 5.0, 15.0, 15.0), Rgba::BLACK);
        let c = add_rect(&mut doc, &mut history, Rect::new(50.0, 50.0, 60.0, 60.0), Rgba::BLACK);
        let union = pathfinder(&doc, &[a, b], BoolOp::Union).unwrap();
        history.execute_all(&mut doc, union, None).unwrap();
        let layer = doc.layers()[0];
        let result = doc.children_of(Some(layer))[0];
        assert!(matches!(doc.shape(result).unwrap().0, Geometry::Bezier(p) if p.closed && p.nodes.len() == 8));
        assert_eq!(pathfinder(&doc, &[result, c], BoolOp::Intersect).err(), Some(PathfinderError::EmptyResult));
        assert_eq!(pathfinder(&doc, &[c], BoolOp::Union).err(), Some(PathfinderError::NeedTwoShapes));
    }
}
