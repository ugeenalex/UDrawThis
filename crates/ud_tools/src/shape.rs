use kurbo::{Point, Rect, Vec2};
use ud_model::{AddNode, Command, Geometry, Node, Primitive, Style};
use ud_scene::{DrawOp, emit_node};

use crate::{Modifiers, PointerEvent, PointerPhase, Tool, ToolCtx};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShapeKind {
    Rectangle,
    Ellipse,
    Triangle,
}

/// Примитив протяжкой: Shift — равные стороны, Alt — от центра.
#[derive(Debug)]
pub struct ShapeTool {
    kind: ShapeKind,
    drag: Option<(Point, Point, Modifiers)>,
}

impl ShapeTool {
    pub fn new(kind: ShapeKind) -> Self {
        Self { kind, drag: None }
    }

    fn primitive(&self, start: Point, end: Point, mods: Modifiers) -> Option<Primitive> {
        let mut delta = end - start;
        if mods.shift {
            let side = delta.x.abs().max(delta.y.abs());
            delta = Vec2::new(side.copysign(delta.x), side.copysign(delta.y));
        }
        let rect = if mods.alt {
            Rect::from_center_size(start, (delta.x.abs() * 2.0, delta.y.abs() * 2.0))
        } else {
            Rect::from_points(start, start + delta)
        };
        if rect.width() < 1e-3 || rect.height() < 1e-3 {
            return None;
        }
        Some(match self.kind {
            ShapeKind::Rectangle => Primitive::Rect { rect, radius: 0.0 },
            ShapeKind::Ellipse => Primitive::Ellipse { rect },
            ShapeKind::Triangle => Primitive::Polygon {
                center: rect.center(),
                radius: rect.width().min(rect.height()) / 2.0,
                sides: 3,
            },
        })
    }

    fn node(&self, primitive: Primitive, ctx: &ToolCtx<'_>) -> Node {
        let name = match self.kind {
            ShapeKind::Rectangle => "Прямоугольник",
            ShapeKind::Ellipse => "Эллипс",
            ShapeKind::Triangle => "Треугольник",
        };
        Node::shape(
            name,
            Geometry::Primitive(primitive),
            Style::fill(ctx.style.fill),
        )
    }
}

impl Tool for ShapeTool {
    fn name(&self) -> &'static str {
        match self.kind {
            ShapeKind::Rectangle => "Прямоугольник",
            ShapeKind::Ellipse => "Эллипс",
            ShapeKind::Triangle => "Треугольник",
        }
    }

    fn on_event(&mut self, event: &PointerEvent, ctx: &ToolCtx<'_>) -> Vec<Box<dyn Command>> {
        match (event.phase, self.drag) {
            (PointerPhase::Press, _) => {
                self.drag = Some((event.pos, event.pos, event.modifiers));
                Vec::new()
            }
            (PointerPhase::Move, Some((start, _, _))) => {
                self.drag = Some((start, event.pos, event.modifiers));
                Vec::new()
            }
            (PointerPhase::Release, Some((start, _, _))) => {
                self.drag = None;
                self.primitive(start, event.pos, event.modifiers)
                    .map(|p| {
                        Box::new(AddNode::new(ctx.target, usize::MAX, self.node(p, ctx)))
                            as Box<dyn Command>
                    })
                    .into_iter()
                    .collect()
            }
            _ => Vec::new(),
        }
    }

    fn overlay(&self, ctx: &ToolCtx<'_>) -> Vec<DrawOp> {
        let Some((start, end, mods)) = self.drag else {
            return Vec::new();
        };
        let Some(primitive) = self.primitive(start, end, mods) else {
            return Vec::new();
        };
        // Превью рисуется тем же кодом, что и документ: временный документ из одного узла.
        let mut preview = ud_model::Document::new(ctx.doc.canvas.clone());
        let layer = preview.root_layers[0];
        AddNode::new(Some(layer), 0, self.node(primitive, ctx)).apply(&mut preview);
        let mut ops = Vec::new();
        emit_node(&preview, layer, kurbo::Affine::IDENTITY, &mut ops);
        ops
    }

    fn cancel(&mut self) {
        self.drag = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ToolStyle;
    use ud_model::Document;

    #[test]
    fn shift_makes_square_alt_from_center() {
        let tool = ShapeTool::new(ShapeKind::Rectangle);
        let p = tool.primitive(
            Point::new(10.0, 10.0),
            Point::new(30.0, 15.0),
            Modifiers {
                shift: true,
                alt: true,
            },
        );
        let Some(Primitive::Rect { rect, .. }) = p else {
            panic!()
        };
        assert_eq!(rect, Rect::new(-10.0, -10.0, 30.0, 30.0));
    }

    #[test]
    fn click_without_drag_adds_nothing() {
        let doc = Document::default();
        let style = ToolStyle::default();
        let ctx = ToolCtx {
            doc: &doc,
            target: Some(doc.root_layers[0]),
            style: &style,
            zoom: 1.0,
        };
        let mut tool = ShapeTool::new(ShapeKind::Ellipse);
        let ev = |phase| PointerEvent {
            phase,
            pos: Point::new(5.0, 5.0),
            pressure: 1.0,
            time: 0.0,
            modifiers: Modifiers::default(),
        };
        tool.on_event(&ev(PointerPhase::Press), &ctx);
        assert!(tool.on_event(&ev(PointerPhase::Release), &ctx).is_empty());
    }
}
