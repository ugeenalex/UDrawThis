use crate::{InputEvent, Overlay, OverlayHandle, PointerEvent, Tool, ToolCtx, ToolKey, ToolOutput, writable_layer};
use kurbo::{BezPath, Point};
use ud_model::command::AddNode;
use ud_model::{BSpline, Geometry, Node, NodeId};

/// Радиус захвата первой точки для замыкания, экранные пиксели.
const CLOSE_RADIUS_PX: f64 = 8.0;

/// B-spline: клик добавляет контрольную точку, кривая идёт плавно рядом с ними.
/// Клик по первой точке замыкает, Enter завершает, Esc отменяет, Backspace убирает точку.
#[derive(Debug, Default)]
pub struct BSplineTool {
    draft: Option<(NodeId, BSpline)>,
    hover: Option<Point>,
}

impl BSplineTool {
    fn near_first(spline: &BSpline, pos: Point, ctx: &ToolCtx<'_>) -> bool {
        spline.ctrl.len() >= 3 && spline.ctrl[0].distance(pos) <= ctx.screen_px(CLOSE_RADIUS_PX)
    }

    fn on_down(&mut self, p: &PointerEvent, ctx: &ToolCtx<'_>) -> ToolOutput {
        if let Some((_, spline)) = &mut self.draft {
            if Self::near_first(spline, p.pos, ctx) {
                spline.closed = true;
                return self.commit(ctx);
            }
            if spline.ctrl.last().is_none_or(|last| last.distance(p.pos) > 1e-6) {
                spline.ctrl.push(p.pos);
            }
            return ToolOutput::default();
        }
        match writable_layer(ctx.doc, ctx.layer) {
            Ok(layer) => {
                self.draft = Some((layer, BSpline { ctrl: vec![p.pos], closed: false }));
                ToolOutput::default()
            }
            Err(msg) => ToolOutput::status(msg),
        }
    }

    fn commit(&mut self, ctx: &ToolCtx<'_>) -> ToolOutput {
        let Some((layer, spline)) = self.draft.take() else { return ToolOutput::default() };
        if spline.ctrl.len() < 2 {
            return ToolOutput::default();
        }
        let geometry = Geometry::BSpline(spline);
        let node = Node::shape("B-сплайн", geometry.clone(), crate::new_shape_style(ctx, &geometry));
        ToolOutput::command(AddNode::new("B-сплайн", node, Some(layer), None))
    }

    /// Черновик с курсором как следующей точкой — для превью.
    fn preview(&self, ctx: &ToolCtx<'_>) -> Option<BSpline> {
        let (_, spline) = self.draft.as_ref()?;
        let mut preview = spline.clone();
        if let Some(hover) = self.hover {
            if Self::near_first(spline, hover, ctx) {
                preview.closed = true;
            } else {
                preview.ctrl.push(hover);
            }
        }
        Some(preview)
    }
}

impl Tool for BSplineTool {
    fn snaps(&self) -> bool {
        true
    }

    fn name(&self) -> &'static str {
        "B-spline"
    }

    fn hint(&self) -> &'static str {
        "Клик — контрольная точка (Shift — под 45°/90° от предыдущей). Клик по первой точке замыкает, Enter — готово, Esc — отмена, Backspace — убрать точку. Alt над контуром — добавить точку, над узлом — удалить."
    }

    fn on_event(&mut self, ev: &InputEvent, ctx: &ToolCtx<'_>) -> ToolOutput {
        // Shift — следующая точка под 0/45/90° от предыдущей
        let last = self.draft.as_ref().and_then(|(_, s)| s.ctrl.last().copied());
        let ev = &crate::input::constrained_45(ev, last);
        match ev {
            InputEvent::Down(p) => {
                self.hover = Some(p.pos);
                self.on_down(p, ctx)
            }
            InputEvent::Move { ev: p, .. } | InputEvent::Up(p) => {
                self.hover = Some(p.pos);
                ToolOutput::default()
            }
            InputEvent::Key(ToolKey::Enter) => self.commit(ctx),
            InputEvent::Key(ToolKey::Split | ToolKey::Join) => ToolOutput::default(),
            InputEvent::Key(ToolKey::Escape) => {
                self.cancel();
                ToolOutput::default()
            }
            InputEvent::Key(ToolKey::Backspace | ToolKey::Delete) => {
                if let Some((_, spline)) = &mut self.draft {
                    spline.ctrl.pop();
                    if spline.ctrl.is_empty() {
                        self.draft = None;
                    }
                }
                ToolOutput::default()
            }
        }
    }

    fn overlay(&self, ctx: &ToolCtx<'_>) -> Overlay {
        let (Some(preview), Some((_, spline))) = (self.preview(ctx), &self.draft) else { return Overlay::default() };
        let style = &ctx.style;
        let mut polygon = BezPath::new();
        for (i, &p) in preview.ctrl.iter().enumerate() {
            if i == 0 { polygon.move_to(p) } else { polygon.line_to(p) }
        }
        let closing = self.hover.is_some_and(|h| Self::near_first(spline, h, ctx));
        Overlay {
            preview: Some((preview.to_bezpath(), style.clone())),
            guides: vec![polygon],
            handles: spline
                .ctrl
                .iter()
                .enumerate()
                .map(|(i, &pos)| OverlayHandle::Control { pos, highlighted: i == 0 && closing })
                .collect(),
            ..Overlay::default()
        }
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
