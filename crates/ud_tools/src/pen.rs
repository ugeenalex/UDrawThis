use crate::{InputEvent, Overlay, OverlayHandle, PointerEvent, Tool, ToolCtx, ToolKey, ToolOutput, writable_layer};
use kurbo::{BezPath, Point};
use ud_model::command::AddNode;
use ud_model::{BezierNode, BezierPath, Geometry, Node, NodeId, NodeType};

/// Радиус захвата первого узла для замыкания контура, экранные пиксели.
const CLOSE_RADIUS_PX: f64 = 8.0;
/// Протяжка короче этого порога — клик (угловой узел), экранные пиксели.
const DRAG_THRESHOLD_PX: f64 = 2.0;

/// Spline (Безье): клик — угловой узел, протяжка — гладкий с ручками,
/// Alt при протяжке — излом (только выходящая ручка). Клик по первому узлу
/// замыкает контур, Enter завершает открытый, Escape отменяет.
#[derive(Debug, Default)]
pub struct PenTool {
    draft: Option<Draft>,
    hover: Option<Point>,
}

#[derive(Debug)]
struct Draft {
    layer: NodeId,
    path: BezierPath,
    /// Узел, у которого сейчас тянут ручки.
    dragging: Option<usize>,
}

impl PenTool {
    fn near_first(draft: &Draft, pos: Point, ctx: &ToolCtx<'_>) -> bool {
        draft.path.nodes.len() >= 2
            && draft.path.nodes.first().is_some_and(|n| n.pos.distance(pos) <= ctx.screen_px(CLOSE_RADIUS_PX))
    }

    fn on_down(&mut self, p: &PointerEvent, ctx: &ToolCtx<'_>) -> ToolOutput {
        if let Some(draft) = &mut self.draft {
            if Self::near_first(draft, p.pos, ctx) {
                draft.path.closed = true;
                return self.commit(ctx);
            }
            draft.path.nodes.push(BezierNode::corner(p.pos));
            draft.dragging = Some(draft.path.nodes.len() - 1);
            return ToolOutput::default();
        }
        match writable_layer(ctx.doc, ctx.layer) {
            Ok(layer) => {
                self.draft = Some(Draft {
                    layer,
                    path: BezierPath { nodes: vec![BezierNode::corner(p.pos)], closed: false },
                    dragging: Some(0),
                });
                ToolOutput::default()
            }
            Err(msg) => ToolOutput::status(msg),
        }
    }

    fn on_drag(&mut self, p: &PointerEvent, ctx: &ToolCtx<'_>) {
        let Some(draft) = &mut self.draft else { return };
        let Some(node) = draft.dragging.and_then(|i| draft.path.nodes.get_mut(i)) else { return };
        let v = p.pos - node.pos;
        if v.hypot() < ctx.screen_px(DRAG_THRESHOLD_PX) {
            node.handle_out = kurbo::Vec2::ZERO;
            node.handle_in = kurbo::Vec2::ZERO;
            node.kind = NodeType::Corner;
        } else if p.mods.alt {
            node.handle_out = v;
            node.kind = NodeType::Corner;
        } else {
            *node = BezierNode::smooth(node.pos, v);
        }
    }

    fn commit(&mut self, ctx: &ToolCtx<'_>) -> ToolOutput {
        let Some(draft) = self.draft.take() else { return ToolOutput::default() };
        if draft.path.nodes.len() < 2 {
            return ToolOutput::default();
        }
        // Открытый контур заливается как замкнутый прямой (как в Illustrator).
        let geometry = Geometry::Bezier(draft.path);
        let node = Node::shape("Кривая", geometry.clone(), crate::new_shape_style(ctx, &geometry));
        ToolOutput::command(AddNode::new("кривая Безье", node, Some(draft.layer), None))
    }
}

impl Tool for PenTool {
    fn snaps(&self) -> bool {
        true
    }

    fn name(&self) -> &'static str {
        "Безье"
    }

    fn hint(&self) -> &'static str {
        "Клик — угол, протяжка — гладкий узел (Alt — излом, Shift — под 45°/90° от предыдущего). Клик по первому узлу замыкает, Enter — готово, Esc — отмена, Backspace — убрать узел. Alt над контуром — добавить точку, над узлом — удалить."
    }

    fn on_event(&mut self, ev: &InputEvent, ctx: &ToolCtx<'_>) -> ToolOutput {
        // Shift — узел (и ручка при протяжке) под 0/45/90° от предыдущего узла
        let last = self.draft.as_ref().and_then(|d| d.path.nodes.last()).map(|n| n.pos);
        let ev = &crate::input::constrained_45(ev, last);
        match ev {
            InputEvent::Down(p) => {
                self.hover = Some(p.pos);
                self.on_down(p, ctx)
            }
            InputEvent::Move { ev: p, pressed } => {
                self.hover = Some(p.pos);
                if *pressed {
                    self.on_drag(p, ctx);
                }
                ToolOutput::default()
            }
            InputEvent::Up(p) => {
                self.hover = Some(p.pos);
                if let Some(draft) = &mut self.draft {
                    draft.dragging = None;
                }
                ToolOutput::default()
            }
            InputEvent::Key(ToolKey::Enter) => self.commit(ctx),
            InputEvent::Key(ToolKey::Split | ToolKey::Join) => ToolOutput::default(),
            InputEvent::Key(ToolKey::Escape) => {
                self.cancel();
                ToolOutput::default()
            }
            InputEvent::Key(ToolKey::Backspace | ToolKey::Delete) => {
                if let Some(draft) = &mut self.draft {
                    draft.path.nodes.pop();
                    if draft.path.nodes.is_empty() {
                        self.draft = None;
                    }
                }
                ToolOutput::default()
            }
        }
    }

    fn overlay(&self, ctx: &ToolCtx<'_>) -> Overlay {
        let Some(draft) = &self.draft else { return Overlay::default() };
        let mut overlay = Overlay { preview: Some((draft.path.to_bezpath(), ctx.style.clone())), ..Overlay::default() };

        if let (Some(hover), None, Some(last)) = (self.hover, draft.dragging, draft.path.nodes.last()) {
            let target = if Self::near_first(draft, hover, ctx) { draft.path.nodes[0].pos } else { hover };
            let mut guide = BezPath::new();
            guide.move_to(last.pos);
            if last.handle_out == kurbo::Vec2::ZERO {
                guide.line_to(target);
            } else {
                guide.quad_to(last.out_point(), target);
            }
            overlay.guides.push(guide);
        }

        let closing = self.hover.is_some_and(|h| Self::near_first(draft, h, ctx));
        for (i, node) in draft.path.nodes.iter().enumerate() {
            for handle in [node.handle_in, node.handle_out] {
                if handle != kurbo::Vec2::ZERO {
                    overlay.handles.push(OverlayHandle::Handle { anchor: node.pos, pos: node.pos + handle });
                }
            }
            overlay.handles.push(OverlayHandle::Node { pos: node.pos, highlighted: i == 0 && closing });
        }
        overlay
    }

    fn finish(&mut self, ctx: &ToolCtx<'_>) -> ToolOutput {
        self.commit(ctx)
    }

    fn cancel(&mut self) {
        self.draft = None;
    }

    fn is_active(&self) -> bool {
        self.draft.is_some()
    }
}
