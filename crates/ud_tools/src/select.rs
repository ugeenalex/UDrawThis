use crate::hit::{shape_at, shape_bounds, shapes_in_rect};
use crate::{InputEvent, Overlay, PointerEvent, Tool, ToolCtx, ToolKey, ToolOutput, next_group};
use kurbo::{Point, Rect};
use ud_model::command::{RemoveNode, TranslateNodes};
use ud_model::{Command, GroupKey, NodeId};

/// Допуск попадания по контуру, экранные пиксели.
pub(crate) const HIT_TOLERANCE_PX: f64 = 4.0;

#[derive(Debug)]
enum Gesture {
    /// Перетаскивание выделения; `last` — позиция предыдущего шага.
    Move { ids: Vec<NodeId>, last: Point, group: GroupKey },
    /// Рамка; `additive` — добавить к текущему выделению (Shift).
    Marquee { start: Point, end: Point, additive: bool },
}

/// Выбор и перемещение: клик — выбрать фигуру, Shift — добавить/убрать,
/// протяжка по фигуре — перенести, по пустому месту — рамка. Delete удаляет.
#[derive(Debug, Default)]
pub struct SelectTool {
    gesture: Option<Gesture>,
}

impl SelectTool {
    fn on_down(&mut self, p: &PointerEvent, ctx: &ToolCtx<'_>) -> ToolOutput {
        let Some(hit) = shape_at(ctx.doc, p.pos, ctx.screen_px(HIT_TOLERANCE_PX)) else {
            self.gesture = Some(Gesture::Marquee { start: p.pos, end: p.pos, additive: p.mods.shift });
            return ToolOutput::default();
        };
        let mut selection = ctx.selection.to_vec();
        if p.mods.shift {
            if let Some(i) = selection.iter().position(|&id| id == hit) {
                selection.remove(i);
                return ToolOutput::select(selection);
            }
            selection.push(hit);
        } else if !selection.contains(&hit) {
            selection = vec![hit];
        }
        let movable: Vec<NodeId> = selection.iter().copied().filter(|&id| ctx.doc.is_editable(id)).collect();
        self.gesture = Some(Gesture::Move { ids: movable, last: p.pos, group: next_group() });
        ToolOutput::select(selection)
    }

    fn on_drag(&mut self, p: &PointerEvent) -> ToolOutput {
        match &mut self.gesture {
            Some(Gesture::Move { ids, last, group }) => {
                let delta = p.pos - *last;
                if ids.is_empty() || delta.hypot2() == 0.0 {
                    return ToolOutput::default();
                }
                *last = p.pos;
                ToolOutput::command(TranslateNodes::new(ids.clone(), delta)).grouped(*group)
            }
            Some(Gesture::Marquee { end, .. }) => {
                *end = p.pos;
                ToolOutput::default()
            }
            None => ToolOutput::default(),
        }
    }

    fn on_up(&mut self, ctx: &ToolCtx<'_>) -> ToolOutput {
        let Some(Gesture::Marquee { start, end, additive }) = self.gesture.take() else { return ToolOutput::default() };
        let found = shapes_in_rect(ctx.doc, Rect::from_points(start, end));
        if !additive {
            return ToolOutput::select(found);
        }
        let mut selection = ctx.selection.to_vec();
        selection.extend(found.into_iter().filter(|id| !ctx.selection.contains(id)));
        ToolOutput::select(selection)
    }

    fn delete(ctx: &ToolCtx<'_>) -> ToolOutput {
        let commands: Vec<Box<dyn Command>> = ctx
            .selection
            .iter()
            .filter(|&&id| ctx.doc.is_editable(id))
            .map(|&id| Box::new(RemoveNode::new(id)) as Box<dyn Command>)
            .collect();
        ToolOutput { commands, select: Some(Vec::new()), ..ToolOutput::default() }
    }
}

impl Tool for SelectTool {
    fn name(&self) -> &'static str {
        "Выбор"
    }

    fn hint(&self) -> &'static str {
        "Клик — выбрать, Shift — добавить/убрать, протяжка — перенести или выбрать рамкой. Delete — удалить, Esc — снять выделение."
    }

    fn on_event(&mut self, ev: &InputEvent, ctx: &ToolCtx<'_>) -> ToolOutput {
        match ev {
            InputEvent::Down(p) => self.on_down(p, ctx),
            InputEvent::Move { ev: p, pressed: true } => self.on_drag(p),
            InputEvent::Move { .. } => ToolOutput::default(),
            InputEvent::Up(_) => self.on_up(ctx),
            InputEvent::Key(ToolKey::Delete | ToolKey::Backspace) => Self::delete(ctx),
            InputEvent::Key(ToolKey::Escape) => {
                self.gesture = None;
                ToolOutput::select(Vec::new())
            }
            InputEvent::Key(ToolKey::Enter) => ToolOutput::default(),
        }
    }

    fn overlay(&self, ctx: &ToolCtx<'_>) -> Overlay {
        let mut overlay = Overlay::default();
        for &id in ctx.selection {
            if let Some((geometry, _)) = ctx.doc.shape(id) {
                overlay.outlines.push(geometry.to_bezpath());
            }
            overlay.boxes.extend(shape_bounds(ctx.doc, id));
        }
        if let Some(Gesture::Marquee { start, end, .. }) = self.gesture {
            overlay.marquee = Some(Rect::from_points(start, end));
        }
        overlay
    }

    fn finish(&mut self, _ctx: &ToolCtx<'_>) -> ToolOutput {
        self.gesture = None;
        ToolOutput::default()
    }

    fn cancel(&mut self) {
        self.gesture = None;
    }

    fn is_active(&self) -> bool {
        self.gesture.is_some()
    }

    fn wants_keys(&self) -> bool {
        // Delete удаляет выделенное, Esc снимает выделение.
        true
    }
}
