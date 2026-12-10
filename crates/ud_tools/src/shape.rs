use crate::corners::{self, CornerGrab, Corners};
use crate::{
    InputEvent, Modifiers, Overlay, ShapeParams, Tool, ToolCtx, ToolCursor, ToolKey, ToolOutput, next_group,
    writable_layer,
};
use kurbo::{Point, Rect, Vec2};
use ud_model::GroupKey;
use ud_model::command::AddNode;
use ud_model::{Geometry, Node, NodeId, Primitive};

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
/// Созданная фигура сразу выделяется; кружки скругления на ней работают,
/// не меняя инструмента.
#[derive(Debug)]
pub struct ShapeTool {
    kind: ShapeKind,
    drag: Option<Drag>,
    /// Протяжка кружка скругления выделенной фигуры.
    corner: Option<(CornerGrab, GroupKey)>,
    /// Указатель над кружком скругления: для курсора.
    over_corner: bool,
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
        Self { kind, drag: None, corner: None, over_corner: false }
    }

    #[must_use]
    pub const fn kind(&self) -> ShapeKind {
        self.kind
    }

    fn primitive(&self, d: &Drag, params: ShapeParams) -> Option<Primitive> {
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
        let mut prim = match self.kind {
            ShapeKind::Rectangle => Primitive::rect(rect),
            ShapeKind::Ellipse => return Some(Primitive::Ellipse { rect }),
            ShapeKind::Triangle => {
                let mut p = Primitive::polygon(rect.center(), rect.width().min(rect.height()) / 2.0, params.sides);
                p.set_pinch(params.pinch);
                p
            }
        };
        prim.set_corner_radius(None, params.corner);
        Some(prim)
    }

    /// Имя новой фигуры: инструмент «Треугольник» рисует и многоугольники, и звёзды.
    fn node_name(prim: &Primitive) -> &'static str {
        match prim {
            Primitive::Polygon { pinch, .. } if *pinch > 0.0 => "Звезда",
            Primitive::Polygon { sides, .. } if *sides != 3 => "Многоугольник",
            Primitive::Polygon { .. } => "Треугольник",
            Primitive::Rect { .. } => "Прямоугольник",
            Primitive::Ellipse { .. } => "Эллипс",
        }
    }

    /// Кружок скругления выделенной фигуры под указателем.
    fn corner_grab(pos: Point, ctx: &ToolCtx<'_>) -> Option<CornerGrab> {
        let (id, prim) = corners::selected_target(ctx)?;
        corners::grab(id, prim, Corners::All, pos, ctx)
    }

    fn style(ctx: &ToolCtx<'_>, prim: &Primitive) -> ud_model::Style {
        crate::new_shape_style(ctx, &Geometry::Primitive(prim.clone()))
    }
}

impl Tool for ShapeTool {
    fn snaps(&self) -> bool {
        true
    }

    fn name(&self) -> &'static str {
        self.kind.name()
    }

    fn hint(&self) -> &'static str {
        "Протяжка задаёт размер. Shift — равные стороны, Alt — от центра, Esc — отмена. Alt над контуром — добавить точку, над узлом — удалить."
    }

    fn on_event(&mut self, ev: &InputEvent, ctx: &ToolCtx<'_>) -> ToolOutput {
        match ev {
            InputEvent::Down(p) if Self::corner_grab(p.pos, ctx).is_some() => {
                self.corner = Self::corner_grab(p.pos, ctx).map(|g| (g, next_group()));
                ToolOutput::default()
            }
            InputEvent::Move { ev: p, pressed: true } if self.corner.is_some() => {
                let Some((grab, group)) = &self.corner else { return ToolOutput::default() };
                grab.drag(p.pos, ctx).map_or_else(ToolOutput::default, |cmd| ToolOutput::command(cmd).grouped(*group))
            }
            InputEvent::Up(_) if self.corner.is_some() => {
                self.corner = None;
                ToolOutput::default()
            }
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
                self.primitive(&d, ctx.shape).map_or_else(ToolOutput::default, |prim| {
                    let name = Self::node_name(&prim);
                    let style = Self::style(ctx, &prim);
                    let node = Node::shape(name, Geometry::Primitive(prim), style);
                    let mut out = ToolOutput::command(AddNode::new(name.to_lowercase(), node, Some(d.layer), None));
                    out.select_created = Some(d.layer);
                    out
                })
            }
            InputEvent::Key(ToolKey::Escape) => {
                self.cancel();
                ToolOutput::default()
            }
            InputEvent::Move { ev: p, pressed: false } => {
                self.over_corner = Self::corner_grab(p.pos, ctx).is_some();
                ToolOutput::default()
            }
            InputEvent::Key(_) => ToolOutput::default(),
        }
    }

    fn overlay(&self, ctx: &ToolCtx<'_>) -> Overlay {
        let preview = self
            .drag
            .as_ref()
            .and_then(|d| self.primitive(d, ctx.shape))
            .map(|p| (p.to_bezpath(), Self::style(ctx, &p)));
        // Выделенная (только что созданная) фигура видна контуром и кружками скругления.
        let outlines =
            ctx.selected_shapes().iter().filter_map(|&id| ctx.doc.shape(id)).map(|(g, _)| g.to_bezpath()).collect();
        let handles = corners::selected_target(ctx)
            .map(|(_, prim)| corners::handles(prim, Corners::All, ctx))
            .unwrap_or_default();
        Overlay { preview, outlines, handles, ..Overlay::default() }
    }

    fn finish(&mut self, _ctx: &ToolCtx<'_>) -> ToolOutput {
        self.cancel();
        ToolOutput::default()
    }

    fn cancel(&mut self) {
        self.drag = None;
        self.corner = None;
    }

    fn is_active(&self) -> bool {
        self.drag.is_some() || self.corner.is_some()
    }

    fn cursor(&self) -> Option<ToolCursor> {
        (self.corner.is_some() || (self.over_corner && self.drag.is_none())).then_some(ToolCursor::CornerHandle)
    }
}
