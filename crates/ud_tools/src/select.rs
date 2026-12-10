use crate::corners::{self, CornerGrab};
use crate::hit::{object_bounds, shape_at, shapes_in_rect};
use crate::transform::{HandleDir, ShapeSnapshot, about, selection_bounds, snapshot, transform_snapshot};
use crate::{
    InputEvent, Overlay, OverlayHandle, PointerEvent, Tool, ToolCtx, ToolCursor, ToolKey, ToolOutput, next_group,
};
use kurbo::{Affine, Point, Rect};
use ud_model::command::{RemoveNode, TranslateNodes};
use ud_model::{Command, GroupKey, NodeId};

/// Допуск попадания по контуру, экранные пиксели.
pub(crate) const HIT_TOLERANCE_PX: f64 = 4.0;
/// Радиус захвата ручки рамки, экранные пиксели.
const HANDLE_GRAB_PX: f64 = 6.0;
/// Зона поворота за углом рамки, экранные пиксели.
const ROTATE_ZONE_PX: f64 = 22.0;
/// Шаг поворота с Shift.
const ROTATE_SNAP: f64 = std::f64::consts::PI / 12.0;
/// Наименьший масштаб: рамка не схлопывается в линию.
const MIN_SCALE: f64 = 1e-3;

/// Что под указателем у выделения.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Grip {
    Scale(HandleDir),
    Rotate,
}

#[derive(Debug)]
enum Gesture {
    /// Перетаскивание выделения; `last` — позиция предыдущего шага.
    /// `duplicate` — с Alt: на первом движении выделение дублируется и тянутся копии.
    Move { last: Point, group: GroupKey, duplicate: bool },
    /// Рамка; `additive` — добавить к текущему выделению (Shift).
    Marquee { start: Point, end: Point, additive: bool },
    /// Масштаб за ручку; геометрия считается от исходной, чтобы не копить ошибку.
    Scale { handle: HandleDir, bounds: Rect, original: Vec<ShapeSnapshot>, group: GroupKey },
    /// Поворот вокруг центра рамки.
    Rotate { center: Point, start: f64, original: Vec<ShapeSnapshot>, group: GroupKey },
    /// Точка скругления угла; `only` — только этот угол, `moved` — была протяжка (иначе щелчок).
    Corner { grab: CornerGrab, only: bool, moved: bool, group: GroupKey },
}

/// Выбор и трансформация, как «Выделение» в Illustrator: клик — выбрать
/// объект (фигуру или группу целиком), Shift — добавить/убрать, протяжка по
/// объекту — перенести (с Alt — тянуть копию), по пустому месту — рамка.
/// Ручки рамки меняют размер, за углами — поворот. Delete удаляет.
#[derive(Debug, Default)]
pub struct SelectTool {
    gesture: Option<Gesture>,
    /// Что под указателем без нажатия: для курсора.
    hover: Option<ToolCursor>,
}

impl SelectTool {
    /// Ручка или зона поворота под точкой.
    fn grip_at(pos: Point, ctx: &ToolCtx<'_>) -> Option<Grip> {
        let bounds = selection_bounds(ctx.doc, ctx.selection)?;
        let grab = ctx.screen_px(HANDLE_GRAB_PX);
        if let Some(&dir) = HandleDir::ALL.iter().find(|d| (d.point(bounds) - pos).hypot() <= grab) {
            return Some(Grip::Scale(dir));
        }
        let zone = ctx.screen_px(ROTATE_ZONE_PX);
        let outside = !bounds.contains(pos);
        let near_corner =
            HandleDir::ALL.iter().filter(|d| d.is_corner()).any(|d| (d.point(bounds) - pos).hypot() <= zone);
        (outside && near_corner).then_some(Grip::Rotate)
    }

    fn on_down(&mut self, p: &PointerEvent, ctx: &ToolCtx<'_>) -> ToolOutput {
        if let Some(grab) = corners::grab(p.pos, ctx) {
            // Alt или уже выделенный угол — скругляется только он, иначе все углы.
            let only = p.mods.alt || ctx.corner == Some(grab.index);
            self.gesture = Some(Gesture::Corner { grab, only, moved: false, group: next_group() });
            return ToolOutput::default();
        }
        if let Some(grip) = Self::grip_at(p.pos, ctx)
            && let Some(bounds) = selection_bounds(ctx.doc, ctx.selection)
        {
            let original = snapshot(ctx.doc, ctx.selection);
            let group = next_group();
            self.gesture = Some(match grip {
                Grip::Scale(handle) => Gesture::Scale { handle, bounds, original, group },
                Grip::Rotate => {
                    let center = bounds.center();
                    Gesture::Rotate { center, start: angle(center, p.pos), original, group }
                }
            });
            return ToolOutput::default();
        }
        let Some(hit) = shape_at(ctx.doc, ctx.isolation, p.pos, ctx.screen_px(HIT_TOLERANCE_PX)) else {
            self.gesture = Some(Gesture::Marquee { start: p.pos, end: p.pos, additive: p.mods.shift });
            return ToolOutput::default();
        };
        let hit = ctx.object_of(hit);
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
        self.gesture = Some(Gesture::Move { last: p.pos, group: next_group(), duplicate: p.mods.alt });
        ToolOutput::select(selection)
    }

    fn on_drag(&mut self, p: &PointerEvent, ctx: &ToolCtx<'_>) -> ToolOutput {
        match &mut self.gesture {
            Some(Gesture::Move { last, group, duplicate }) => {
                // Выделение берётся на каждом шаге: после Alt-дублирования в нём уже копии.
                let ids: Vec<NodeId> = ctx.selection.iter().copied().filter(|&id| ctx.doc.is_editable(id)).collect();
                let delta = p.pos - *last;
                if ids.is_empty() || delta.hypot2() == 0.0 {
                    return ToolOutput::default();
                }
                if *duplicate {
                    // Сдвиг этого шага не теряется: `last` остаётся прежним до следующего движения.
                    *duplicate = false;
                    return ToolOutput { duplicate: Some(*group), ..ToolOutput::default() };
                }
                *last = p.pos;
                ToolOutput::command(TranslateNodes::new(ids, delta)).grouped(*group)
            }
            Some(Gesture::Marquee { end, .. }) => {
                *end = p.pos;
                ToolOutput::default()
            }
            Some(Gesture::Scale { handle, bounds, original, group }) => {
                let a = scale_affine(*handle, *bounds, p.pos, p.mods.shift, p.mods.alt);
                transform_snapshot("масштаб", original, a)
                    .map_or_else(ToolOutput::default, |cmd| ToolOutput::command(cmd).grouped(*group))
            }
            Some(Gesture::Rotate { center, start, original, group }) => {
                let mut turn = angle(*center, p.pos) - *start;
                if p.mods.shift {
                    turn = (turn / ROTATE_SNAP).round() * ROTATE_SNAP;
                }
                let a = about(center.to_vec2(), Affine::rotate(turn));
                transform_snapshot("поворот", original, a)
                    .map_or_else(ToolOutput::default, |cmd| ToolOutput::command(cmd).grouped(*group))
            }
            Some(Gesture::Corner { grab, only, moved, group }) => {
                *moved = true;
                grab.drag(p.pos, *only, ctx)
                    .map_or_else(ToolOutput::default, |cmd| ToolOutput::command(cmd).grouped(*group))
            }
            None => ToolOutput::default(),
        }
    }

    fn on_up(&mut self, ctx: &ToolCtx<'_>) -> ToolOutput {
        let gesture = self.gesture.take();
        if let Some(Gesture::Corner { grab, only, moved, .. }) = gesture {
            // Щелчок выделяет угол или снимает выделение с него; протяжка оставляет выделенным то, что правила.
            let corner = match (moved, only) {
                (false, _) => (ctx.corner != Some(grab.index)).then_some(grab.index),
                (true, true) => Some(grab.index),
                (true, false) => None,
            };
            return ToolOutput { corner: Some(corner), ..ToolOutput::default() };
        }
        let Some(Gesture::Marquee { start, end, additive }) = gesture else { return ToolOutput::default() };
        let mut found: Vec<NodeId> = Vec::new();
        for id in shapes_in_rect(ctx.doc, ctx.isolation, Rect::from_points(start, end)) {
            let object = ctx.object_of(id);
            if !found.contains(&object) {
                found.push(object);
            }
        }
        if !additive {
            return ToolOutput::select(found);
        }
        let mut selection = ctx.selection.to_vec();
        selection.extend(found.into_iter().filter(|id| !ctx.selection.contains(id)));
        ToolOutput::select(selection)
    }

    fn on_hover(&mut self, pos: Point, ctx: &ToolCtx<'_>) {
        if corners::grab(pos, ctx).is_some() {
            self.hover = Some(ToolCursor::CornerHandle);
            return;
        }
        self.hover = match Self::grip_at(pos, ctx) {
            Some(Grip::Rotate) => Some(ToolCursor::Rotate),
            Some(Grip::Scale(dir)) => Some(resize_cursor(dir)),
            None => shape_at(ctx.doc, ctx.isolation, pos, ctx.screen_px(HIT_TOLERANCE_PX)).map(|_| ToolCursor::Move),
        };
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

fn angle(center: Point, p: Point) -> f64 {
    (p - center).atan2()
}

fn resize_cursor(dir: HandleDir) -> ToolCursor {
    match (dir.x, dir.y) {
        (0, _) => ToolCursor::ResizeVertical,
        (_, 0) => ToolCursor::ResizeHorizontal,
        (x, y) if x == y => ToolCursor::ResizeNwSe,
        _ => ToolCursor::ResizeNeSw,
    }
}

/// Масштаб за ручку `handle`: неподвижна противоположная ручка (с Alt — центр),
/// с Shift угловая ручка сохраняет пропорции.
fn scale_affine(handle: HandleDir, bounds: Rect, pos: Point, uniform: bool, from_center: bool) -> Affine {
    let anchor = if from_center { bounds.center() } else { handle.opposite().point(bounds) };
    let grabbed = handle.point(bounds);
    let factor = |dir: i8, to: f64, from: f64, anchor: f64| {
        let span = from - anchor;
        if dir == 0 || span.abs() < 1e-9 {
            return 1.0;
        }
        let k = (to - anchor) / span;
        if k.abs() < MIN_SCALE { MIN_SCALE.copysign(k) } else { k }
    };
    let mut sx = factor(handle.x, pos.x, grabbed.x, anchor.x);
    let mut sy = factor(handle.y, pos.y, grabbed.y, anchor.y);
    if uniform && handle.is_corner() {
        let k = sx.abs().max(sy.abs());
        sx = k.copysign(sx);
        sy = k.copysign(sy);
    }
    about(anchor.to_vec2(), Affine::scale_non_uniform(sx, sy))
}

impl Tool for SelectTool {
    fn name(&self) -> &'static str {
        "Выбор"
    }

    fn hint(&self) -> &'static str {
        "Клик — выбрать, Shift — добавить/убрать, протяжка — перенести (Alt — копию) или выбрать рамкой. Двойной клик — войти в группу. Ручки рамки — размер (Shift — пропорционально, Alt — от центра), за углом — поворот (Shift — шаг 15°). Кружки в углах — скругление: щелчок выделяет угол, протяжка скругляет все углы или выделенный (Alt — только этот). Delete — удалить."
    }

    fn on_event(&mut self, ev: &InputEvent, ctx: &ToolCtx<'_>) -> ToolOutput {
        match ev {
            InputEvent::Down(p) => {
                let mut out = self.on_down(p, ctx);
                // Щелчок мимо точек скругления возвращает правку ко всем углам.
                if ctx.corner.is_some() && !matches!(self.gesture, Some(Gesture::Corner { .. })) {
                    out.corner = Some(None);
                }
                out
            }
            InputEvent::Move { ev: p, pressed: true } => self.on_drag(p, ctx),
            InputEvent::Move { ev: p, pressed: false } => {
                self.on_hover(p.pos, ctx);
                ToolOutput::default()
            }
            InputEvent::Up(_) => self.on_up(ctx),
            InputEvent::Key(ToolKey::Delete | ToolKey::Backspace) => Self::delete(ctx),
            InputEvent::Key(ToolKey::Escape) => {
                self.gesture = None;
                // Сначала снимается выделение угла, затем выделение фигур.
                if ctx.corner.is_some() {
                    return ToolOutput { corner: Some(None), ..ToolOutput::default() };
                }
                ToolOutput::select(Vec::new())
            }
            InputEvent::Key(ToolKey::Enter | ToolKey::Split | ToolKey::Join) => ToolOutput::default(),
        }
    }

    fn overlay(&self, ctx: &ToolCtx<'_>) -> Overlay {
        let mut overlay = Overlay::default();
        for id in ctx.selected_shapes() {
            if let Some((geometry, _)) = ctx.doc.shape(id) {
                overlay.outlines.push(geometry.to_bezpath());
            }
        }
        // Рамка у каждого объекта, если их несколько; выделение слоя или папки — одной рамкой.
        if ctx.selection.len() > 1 && !ctx.merged {
            overlay.boxes.extend(ctx.selection.iter().filter_map(|&id| object_bounds(ctx.doc, id)));
        }
        if let Some(bounds) = selection_bounds(ctx.doc, ctx.selection) {
            overlay.boxes.push(bounds);
            overlay.handles.extend(HandleDir::ALL.iter().map(|d| OverlayHandle::Transform { pos: d.point(bounds) }));
        }
        overlay.handles.extend(corners::handles(ctx));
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

    fn cursor(&self) -> Option<ToolCursor> {
        match &self.gesture {
            Some(Gesture::Scale { handle, .. }) => Some(resize_cursor(*handle)),
            Some(Gesture::Rotate { .. }) => Some(ToolCursor::Rotate),
            Some(Gesture::Move { .. }) => Some(ToolCursor::Move),
            Some(Gesture::Corner { .. }) => Some(ToolCursor::CornerHandle),
            Some(Gesture::Marquee { .. }) => None,
            None => self.hover,
        }
    }

    fn wants_keys(&self) -> bool {
        // Delete удаляет выделенное, Esc снимает выделение.
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn corner_scale_keeps_opposite_corner() {
        let bounds = Rect::new(0.0, 0.0, 10.0, 20.0);
        let a = scale_affine(HandleDir { x: 1, y: 1 }, bounds, Point::new(20.0, 30.0), false, false);
        assert!((a * Point::ZERO - Point::ZERO).hypot() < 1e-9);
        assert!((a * Point::new(10.0, 20.0) - Point::new(20.0, 30.0)).hypot() < 1e-9);
    }

    #[test]
    fn shift_keeps_proportions_and_edge_scales_one_axis() {
        let bounds = Rect::new(0.0, 0.0, 10.0, 10.0);
        let a = scale_affine(HandleDir { x: 1, y: 1 }, bounds, Point::new(30.0, 15.0), true, false);
        assert!((a * Point::new(10.0, 10.0) - Point::new(30.0, 30.0)).hypot() < 1e-9);
        let a = scale_affine(HandleDir { x: 1, y: 0 }, bounds, Point::new(20.0, 99.0), false, false);
        assert!((a * Point::new(10.0, 10.0) - Point::new(20.0, 10.0)).hypot() < 1e-9);
    }
}
