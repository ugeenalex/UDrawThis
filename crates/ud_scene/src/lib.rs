//! Сборщик сцены: модель → плоский список [`DrawOp`] → бэкенд.
//!
//! Холст и экспорт строятся одним и тем же кодом, поэтому PNG совпадает
//! с тем, что видно на экране. Обводки разворачиваются в заливки здесь,
//! бэкенды умеют только заливать пути.

use kurbo::{Affine, BezPath, Rect, Shape};
use ud_model::{
    BlendMode, BrushKind, Document, FillRule, LineCap, LineJoin, NodeId, NodeKind, Paint, Rgba, StrokeStyle, Style,
};

/// Операция отрисовки, независимая от бэкенда.
#[derive(Clone, Debug, PartialEq)]
pub enum DrawOp {
    /// Начать изолированный слой; закрывается [`DrawOp::PopLayer`].
    PushLayer {
        blend: BlendMode,
        opacity: f32,
    },
    Fill {
        path: BezPath,
        rule: FillRule,
        color: Rgba,
    },
    PopLayer,
}

/// Бэкенд, который умеет исполнить список операций.
pub trait RenderBackend {
    type Target;
    /// `transform` переводит координаты документа в пиксели цели.
    fn render(&mut self, ops: &[DrawOp], transform: Affine, target: &mut Self::Target);
}

/// Что включить в сцену документа.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SceneOptions {
    pub background: bool,
    pub hidden_layers: bool,
    /// Применять ли прозрачность и режим наложения самого слоя.
    pub layer_effects: bool,
}

impl Default for SceneOptions {
    fn default() -> Self {
        Self { background: true, hidden_layers: false, layer_effects: true }
    }
}

/// Допуск аппроксимации обводок в единицах документа.
const STROKE_TOLERANCE: f64 = 0.05;

/// Сцена всего документа (холст).
#[must_use]
pub fn build_document(doc: &Document, opts: SceneOptions) -> Vec<DrawOp> {
    let mut ops = Vec::new();
    if opts.background
        && let Some(color) = doc.canvas.background
    {
        let rect = Rect::new(0.0, 0.0, f64::from(doc.canvas.width), f64::from(doc.canvas.height));
        ops.push(DrawOp::Fill { path: rect.to_path(0.1), rule: FillRule::NonZero, color });
    }
    for &layer in doc.layers() {
        build_node(doc, layer, opts, &mut ops);
    }
    ops
}

/// Сцена одного слоя (для экспорта по слоям).
#[must_use]
pub fn build_layer(doc: &Document, layer: NodeId, opts: SceneOptions) -> Vec<DrawOp> {
    let mut ops = Vec::new();
    build_node(doc, layer, opts, &mut ops);
    ops
}

fn build_node(doc: &Document, id: NodeId, opts: SceneOptions, ops: &mut Vec<DrawOp>) {
    let Some(node) = doc.node(id) else { return };
    if !node.visible && !opts.hidden_layers {
        return;
    }
    let (opacity, blend) = if opts.layer_effects { (node.opacity, node.blend) } else { (1.0, BlendMode::Normal) };
    match &node.kind {
        NodeKind::Layer { children, .. } => {
            // Обычный слой без прозрачности не требует отдельного буфера.
            let isolated = blend != BlendMode::Normal || opacity < 1.0;
            if isolated {
                ops.push(DrawOp::PushLayer { blend, opacity });
            }
            for &child in children {
                build_node(doc, child, opts, ops);
            }
            if isolated {
                ops.push(DrawOp::PopLayer);
            }
        }
        NodeKind::Shape { geometry, style } => {
            let path = geometry.to_bezpath();
            // Удалённая кисть не ломает фигуру: рисуется простая обводка.
            let brush = style.stroke.and_then(|s| s.brush).and_then(|id| doc.brush(id)).map(|b| &b.kind);
            push_shape(&path, style, brush, opacity, ops);
        }
    }
}

/// Операции для одной фигуры: заливка, затем обводка (простая или кистью).
pub fn push_shape(path: &BezPath, style: &Style, brush: Option<&BrushKind>, opacity: f32, ops: &mut Vec<DrawOp>) {
    if let Some(Paint::Solid(color)) = style.fill {
        ops.push(DrawOp::Fill { path: path.clone(), rule: style.fill_rule, color: color.with_alpha_factor(opacity) });
    }
    if let Some(stroke) = style.stroke
        && stroke.width > 0.0
    {
        let Paint::Solid(color) = stroke.paint;
        let outline = brush.map_or_else(
            || stroke_outline(path, stroke),
            |kind| ud_brush::outline(path, stroke.width, kind, STROKE_TOLERANCE),
        );
        ops.push(DrawOp::Fill { path: outline, rule: FillRule::NonZero, color: color.with_alpha_factor(opacity) });
    }
}

fn stroke_outline(path: &BezPath, stroke: StrokeStyle) -> BezPath {
    kurbo::stroke(
        path.iter(),
        &kurbo::Stroke::new(stroke.width)
            .with_join(map_join(stroke.join))
            .with_start_cap(map_cap(stroke.cap))
            .with_end_cap(map_cap(stroke.cap)),
        &kurbo::StrokeOpts::default(),
        STROKE_TOLERANCE,
    )
}

const fn map_cap(cap: LineCap) -> kurbo::Cap {
    match cap {
        LineCap::Butt => kurbo::Cap::Butt,
        LineCap::Round => kurbo::Cap::Round,
        LineCap::Square => kurbo::Cap::Square,
    }
}

const fn map_join(join: LineJoin) -> kurbo::Join {
    match join {
        LineJoin::Miter => kurbo::Join::Miter,
        LineJoin::Round => kurbo::Join::Round,
        LineJoin::Bevel => kurbo::Join::Bevel,
    }
}

/// Габариты непустых заливок сцены.
#[must_use]
pub fn bounds(ops: &[DrawOp]) -> Option<Rect> {
    ops.iter()
        .filter_map(|op| match op {
            DrawOp::Fill { path, .. } if !path.is_empty() => Some(path.bounding_box()),
            _ => None,
        })
        .reduce(|a, b| a.union(b))
}

#[cfg(test)]
mod tests {
    use super::*;
    use kurbo::Point;
    use ud_model::{BezierNode, BezierPath, Geometry, History, Node, command::AddNode};

    fn doc_with_line() -> Document {
        let mut doc = Document::default();
        let layer = doc.layers()[0];
        let geom = Geometry::Bezier(BezierPath {
            nodes: vec![BezierNode::corner(Point::new(10.0, 10.0)), BezierNode::corner(Point::new(100.0, 10.0))],
            closed: false,
        });
        History::default()
            .execute(
                &mut doc,
                Box::new(AddNode::new("", Node::shape("линия", geom, Style::default()), Some(layer), None)),
            )
            .unwrap();
        doc
    }

    #[test]
    fn stroke_is_expanded_to_fill() {
        let doc = doc_with_line();
        let ops = build_document(&doc, SceneOptions { background: false, ..SceneOptions::default() });
        assert_eq!(ops.len(), 1);
        let b = bounds(&ops).unwrap();
        // Ширина 3 и круглые концы: 1.5 в каждую сторону.
        assert!((b.x0 - 8.5).abs() < 0.1 && (b.x1 - 101.5).abs() < 0.1, "{b:?}");
    }

    #[test]
    fn hidden_layer_is_skipped_unless_requested() {
        let mut doc = doc_with_line();
        let layer = doc.layers()[0];
        let mut props = doc.node(layer).unwrap().props();
        props.visible = false;
        History::default().execute(&mut doc, Box::new(ud_model::command::SetNodeProps::new(layer, props))).unwrap();
        let opts = SceneOptions { background: false, ..SceneOptions::default() };
        assert!(build_document(&doc, opts).is_empty());
        assert_eq!(build_layer(&doc, layer, SceneOptions { hidden_layers: true, ..opts }).len(), 1);
    }
}
