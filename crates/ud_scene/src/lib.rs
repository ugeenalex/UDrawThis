//! Преобразует документ в плоский список команд отрисовки.
//!
//! Обводки разворачиваются в заливки ещё здесь, поэтому любой бэкенд
//! (vello на экране, CPU при экспорте) получает одинаковую геометрию.

use kurbo::{Affine, BezPath, Cap, Join, Stroke, StrokeOpts};
use peniko::{Brush, Color, ColorStop, Gradient, Mix};
use ud_model::{BlendMode, Document, FillRule, GradientStop, Node, NodeId, NodeKind, Paint, Rgba};

/// Допуск аппроксимации обводок, в единицах документа.
const STROKE_TOLERANCE: f64 = 0.05;

// Fill — основной и самый частый вариант, упаковка в Box дала бы лишнюю аллокацию на каждую фигуру.
#[allow(clippy::large_enum_variant)]
#[derive(Debug, Clone)]
pub enum DrawOp {
    /// Начало изолированного слоя с режимом наложения и прозрачностью.
    PushLayer {
        blend: peniko::BlendMode,
        alpha: f32,
    },
    /// Заливка пути в координатах документа.
    Fill {
        path: BezPath,
        rule: peniko::Fill,
        brush: Brush,
        transform: Affine,
    },
    PopLayer,
}

/// Собирает команды для всего видимого документа.
pub fn build(doc: &Document) -> Vec<DrawOp> {
    let mut ops = Vec::new();
    for &id in &doc.root_layers {
        emit_node(doc, id, Affine::IDENTITY, &mut ops);
    }
    ops
}

/// Команды для одного узла с потомками (используется и для превью инструментов).
pub fn emit_node(doc: &Document, id: NodeId, parent: Affine, ops: &mut Vec<DrawOp>) {
    let Some(node) = doc.node(id) else { return };
    if !node.visible {
        return;
    }
    let transform = parent * node.transform;
    let isolated = needs_layer(node);
    if isolated {
        ops.push(DrawOp::PushLayer {
            blend: to_blend(node.blend),
            alpha: node.opacity,
        });
    }
    match &node.kind {
        NodeKind::Layer { children } | NodeKind::Group { children } => {
            for &child in children {
                emit_node(doc, child, transform, ops);
            }
        }
        NodeKind::Shape { geom, style } => {
            // Прозрачность фигуры без смены режима применяется к краске, без отдельного слоя.
            let alpha = if isolated { 1.0 } else { node.opacity };
            let path = geom.to_path();
            if let Some(fill) = &style.fill {
                ops.push(DrawOp::Fill {
                    path: path.clone(),
                    rule: to_fill(style.fill_rule),
                    brush: to_brush(fill, alpha),
                    transform,
                });
            }
            if let Some(stroke) = &style.stroke {
                ops.push(stroke_op(
                    &path,
                    stroke.width,
                    &stroke.paint,
                    alpha,
                    transform,
                ));
            }
        }
    }
    if isolated {
        ops.push(DrawOp::PopLayer);
    }
}

/// Обводка как заливка контура, круглые концы и стыки — естественный вид для рисования.
pub fn stroke_op(
    path: &BezPath,
    width: f64,
    paint: &Paint,
    alpha: f32,
    transform: Affine,
) -> DrawOp {
    let style = Stroke::new(width)
        .with_caps(Cap::Round)
        .with_join(Join::Round);
    let outline = kurbo::stroke(
        path.iter(),
        &style,
        &StrokeOpts::default(),
        STROKE_TOLERANCE,
    );
    DrawOp::Fill {
        path: outline,
        rule: peniko::Fill::NonZero,
        brush: to_brush(paint, alpha),
        transform,
    }
}

fn needs_layer(node: &Node) -> bool {
    let is_container = matches!(node.kind, NodeKind::Layer { .. } | NodeKind::Group { .. });
    node.blend != BlendMode::Normal || (is_container && node.opacity < 1.0)
}

pub fn to_color(c: Rgba, alpha: f32) -> Color {
    Color::new([c.r, c.g, c.b, c.a * alpha])
}

pub fn to_brush(paint: &Paint, alpha: f32) -> Brush {
    let stops = |stops: &[GradientStop]| -> Vec<ColorStop> {
        stops
            .iter()
            .map(|s| ColorStop::from((s.offset, to_color(s.color, alpha))))
            .collect()
    };
    match paint {
        Paint::Solid(c) => Brush::Solid(to_color(*c, alpha)),
        Paint::Linear {
            start,
            end,
            stops: s,
        } => Brush::Gradient(Gradient::new_linear(*start, *end).with_stops(stops(s).as_slice())),
        Paint::Radial {
            center,
            radius,
            stops: s,
        } => Brush::Gradient(
            Gradient::new_radial(*center, *radius as f32).with_stops(stops(s).as_slice()),
        ),
    }
}

fn to_fill(rule: FillRule) -> peniko::Fill {
    match rule {
        FillRule::NonZero => peniko::Fill::NonZero,
        FillRule::EvenOdd => peniko::Fill::EvenOdd,
    }
}

pub fn to_blend(mode: BlendMode) -> peniko::BlendMode {
    let mix = match mode {
        BlendMode::Normal => Mix::Normal,
        BlendMode::Multiply => Mix::Multiply,
        BlendMode::Screen => Mix::Screen,
        BlendMode::Overlay => Mix::Overlay,
        BlendMode::Darken => Mix::Darken,
        BlendMode::Lighten => Mix::Lighten,
        BlendMode::ColorDodge => Mix::ColorDodge,
        BlendMode::ColorBurn => Mix::ColorBurn,
        BlendMode::HardLight => Mix::HardLight,
        BlendMode::SoftLight => Mix::SoftLight,
        BlendMode::Difference => Mix::Difference,
        BlendMode::Exclusion => Mix::Exclusion,
        BlendMode::Hue => Mix::Hue,
        BlendMode::Saturation => Mix::Saturation,
        BlendMode::Color => Mix::Color,
        BlendMode::Luminosity => Mix::Luminosity,
    };
    mix.into()
}

#[cfg(test)]
mod tests {
    use super::*;
    use kurbo::Rect;
    use ud_model::{AddNode, Command, Geometry, Primitive, Style};

    #[test]
    fn stroke_becomes_fill_and_hidden_nodes_are_skipped() {
        let mut doc = Document::default();
        let layer = doc.root_layers[0];
        let rect = Rect::new(0.0, 0.0, 20.0, 20.0);
        let shape = Node::shape(
            "Квадрат",
            Geometry::Primitive(Primitive::Rect { rect, radius: 0.0 }),
            Style::stroke(Rgba::BLACK, 4.0),
        );
        AddNode::new(Some(layer), 0, shape).apply(&mut doc);
        let ops = build(&doc);
        assert_eq!(ops.len(), 1);
        assert!(matches!(
            &ops[0],
            DrawOp::Fill {
                rule: peniko::Fill::NonZero,
                ..
            }
        ));

        doc.node_mut(layer).unwrap().visible = false;
        assert!(build(&doc).is_empty());
    }

    #[test]
    fn blended_layer_is_isolated() {
        let mut doc = Document::default();
        let layer = doc.root_layers[0];
        doc.node_mut(layer).unwrap().blend = BlendMode::Multiply;
        let ops = build(&doc);
        assert!(matches!(ops.first(), Some(DrawOp::PushLayer { .. })));
        assert!(matches!(ops.last(), Some(DrawOp::PopLayer)));
    }
}
