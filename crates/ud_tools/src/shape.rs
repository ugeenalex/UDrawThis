use crate::{InputEvent, Modifiers, Overlay, Tool, ToolCtx, ToolKey, ToolOutput, writable_layer};
use kurbo::{Point, Rect, Vec2};
use ud_model::command::AddNode;
use ud_model::{Geometry, Node, NodeId, Paint, Primitive, Rgba};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ShapeKind {
    Rectangle,
    Ellipse,
    Triangle,
}

impl ShapeKind {
    const fn name(self) -> &'static str {
        match self {
            Self::Rectangle => "Прямоугольник",
            Self::Ellipse => "Эллипс",
            Self::Triangle => "Треугольник",
        }
    }
}

/// Примитив протяжкой: Shift — равные стороны, Alt — от центра.
#[derive(Debug)]
pub struct ShapeTool {
    kind: ShapeKind,
    drag: Option<Drag>,
}

#[derive(Clone, Copy, Debug)]
struct Drag {
    layer: NodeId,
    start: Point,
    end: Point,
    mods: Modifiers,
}

impl ShapeTool {
    #[must_use]
    pub const fn new(kind: ShapeKind) -> Self {
        Self { kind, drag: None }
    }

    #[must_use]
    pub const fn kind(&self) -> ShapeKind {
        self.kind
    }

    fn primitive(&self, d: &Drag) -> Option<Primitive> {
        let mut delta = d.end - d.start;
        if d.mods.shift {
            let side = delta.x.abs().max(delta.y.abs());
            delta = Vec2::new(side.copysign(delta.x), side.copysign(delta.y));
        }
        let rect = if d.mods.alt {
            Rect::from_center_size(d.start, (delta.x.abs() * 2.0, delta.y.abs() * 2.0))
        } else {
            Rect::from_points(d.start, d.start + delta)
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

    fn style(ctx: &ToolCtx<'_>) -> ud_model::Style {
        let mut style = ctx.style;
        // Фигура без заливки и обводки была бы невидимой.
        if style.fill.is_none() && style.stroke.is_none() {
            style.fill = Some(Paint::Solid(Rgba::BLACK));
        }
        style
    }
}

impl Tool for ShapeTool {
    fn name(&self) -> &'static str {
        self.kind.name()
    }

    fn hint(&self) -> &'static str {
        "Протяжка задаёт размер. Shift — равные стороны, Alt — от центра, Esc — отмена."
    }

    fn on_event(&mut self, ev: &InputEvent, ctx: &ToolCtx<'_>) -> ToolOutput {
        match ev {
            InputEvent::Down(p) => match writable_layer(ctx.doc, ctx.layer) {
                Ok(layer) => {
                    self.drag = Some(Drag { layer, start: p.pos, end: p.pos, mods: p.mods });
                    ToolOutput::default()
                }
                Err(msg) => ToolOutput::status(msg),
            },
            InputEvent::Move { ev: p, pressed: true } => {
                if let Some(d) = &mut self.drag {
                    d.end = p.pos;
                    d.mods = p.mods;
                }
                ToolOutput::default()
            }
            InputEvent::Up(p) => {
                let Some(mut d) = self.drag.take() else { return ToolOutput::default() };
                d.end = p.pos;
                d.mods = p.mods;
                self.primitive(&d).map_or_else(ToolOutput::default, |prim| {
                    let node = Node::shape(self.kind.name(), Geometry::Primitive(prim), Self::style(ctx));
                    ToolOutput::command(AddNode::new(self.kind.name().to_lowercase(), node, Some(d.layer), None))
                })
            }
            InputEvent::Key(ToolKey::Escape) => {
                self.cancel();
                ToolOutput::default()
            }
            InputEvent::Move { pressed: false, .. } | InputEvent::Key(_) => ToolOutput::default(),
        }
    }

    fn overlay(&self, ctx: &ToolCtx<'_>) -> Overlay {
        let preview = self.drag.as_ref().and_then(|d| self.primitive(d)).map(|p| (p.to_bezpath(), Self::style(ctx)));
        Overlay { preview, ..Overlay::default() }
    }

    fn finish(&mut self, _ctx: &ToolCtx<'_>) -> ToolOutput {
        self.cancel();
        ToolOutput::default()
    }

    fn cancel(&mut self) {
        self.drag = None;
    }

    fn is_active(&self) -> bool {
        self.drag.is_some()
    }
}
