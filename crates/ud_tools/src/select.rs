use crate::corners::{self, CornerGrab, Corners};
use crate::hit::{shape_at, shapes_in_rect};
use crate::transform::{
    Frame, HandleDir, MAX_SKEW, Snapshot, about, rotation_center, selection_bounds, selection_frame, snapshot,
    transform_snapshot,
};
use crate::{
    InputEvent, Overlay, OverlayHandle, PointerEvent, SnapLine, Tool, ToolCtx, ToolCursor, ToolKey, ToolOutput,
    next_group,
};
use kurbo::{Affine, Point, Rect, Vec2};
use ud_model::command::{RemoveNode, TranslateNodes};
use ud_model::{Command, GroupKey, NodeId};

/// Допуск попадания по контуру, экранные пиксели.
pub(crate) const HIT_TOLERANCE_PX: f64 = 4.0;
/// Радиус захвата ручки рамки, экранные пиксели.
const HANDLE_GRAB_PX: f64 = 6.0;
/// Зона поворота за углом рамки, экранные пиксели.
const ROTATE_ZONE_PX: f64 = 22.0;
/// Зона наклона за стороной рамки, экранные пиксели.
const SKEW_ZONE_PX: f64 = 12.0;
/// Шаг поворота и наклона с Shift.
const ROTATE_SNAP: f64 = std::f64::consts::PI / 12.0;
/// Наименьший масштаб: рамка не схлопывается в линию.
const MIN_SCALE: f64 = 1e-3;

/// Что под указателем у выделения.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Grip {
    Scale(HandleDir),
    Rotate,
    /// Сторона рамки.
    Skew(HandleDir),
}

#[derive(Debug)]
enum Gesture {
    /// Перетаскивание выделения от точки `start`; `applied` — сдвиг, уже отданный командами,
    /// `bounds` — рамка выделения при нажатии (для привязки краёв и центра).
    /// `duplicate` — с Alt: на первом движении выделение дублируется и тянутся копии.
    Move { start: Point, applied: Vec2, bounds: Option<Rect>, group: GroupKey, duplicate: bool },
    /// Рамка; `additive` — добавить к текущему выделению (Shift).
    Marquee { start: Point, end: Point, additive: bool },
    /// Масштаб за ручку; геометрия считается от исходной, чтобы не копить ошибку.
    Scale { handle: HandleDir, frame: Frame, original: Snapshot, group: GroupKey },
    /// Поворот вокруг центра выделения.
    Rotate { center: Point, start: f64, original: Snapshot, group: GroupKey },
    /// Наклон: сторона `side` едет вдоль себя, противоположная стоит (с Alt — центр).
    Skew { side: HandleDir, frame: Frame, start: Point, original: Snapshot, group: GroupKey },
    /// Точка скругления: скругляет все углы фигуры разом.
    Corner { grab: CornerGrab, group: GroupKey },
}

/// Выбор и трансформация, как «Выделение» в Illustrator: клик — выбрать
/// объект (фигуру или группу целиком), Shift — добавить/убрать, протяжка по
/// объекту — перенести (с Alt — тянуть копию), по пустому месту — рамка.
/// Ручки рамки меняют размер, за углами — поворот, за сторонами — наклон. Delete удаляет.
#[derive(Debug, Default)]
pub struct SelectTool {
    gesture: Option<Gesture>,
    /// Что под указателем без нажатия: для курсора.
    hover: Option<ToolCursor>,
    /// Линии привязки текущего жеста.
    snaps: Vec<SnapLine>,
}

impl SelectTool {
    /// Ручка или зона поворота под точкой.
    fn grip_at(pos: Point, ctx: &ToolCtx<'_>) -> Option<Grip> {
        let frame = selection_frame(ctx.doc, ctx.selection)?;
        let grab = ctx.screen_px(HANDLE_GRAB_PX);
        if let Some(&dir) = HandleDir::ALL.iter().find(|&&d| (frame.point(d) - pos).hypot() <= grab) {
            return Some(Grip::Scale(dir));
        }
        if frame.rect.contains(frame.local(pos)) {
            return None;
        }
        let corner_zone = ctx.screen_px(ROTATE_ZONE_PX);
        let side = HandleDir::ALL.into_iter().filter(|d| !d.is_corner()).find(|&d| {
            let [a, b] = d.side_ends().map(|end| frame.point(end));
            let (edge, len) = (b - a, (b - a).hypot());
            // у углов стороны — поворот; на короткой ему остаётся по четверти
            let margin = corner_zone.min(len / 4.0);
            let along = (pos - a).dot(edge) / len;
            let off = ((pos - a).cross(edge) / len).abs();
            frame.span(d) > 1e-9 && off <= ctx.screen_px(SKEW_ZONE_PX) && (margin..=len - margin).contains(&along)
        });
        if let Some(side) = side {
            return Some(Grip::Skew(side));
        }
        let near_corner = frame.corners().iter().any(|&c| (c - pos).hypot() <= corner_zone);
        near_corner.then_some(Grip::Rotate)
    }

    /// Точка скругления под указателем у единственной выделенной фигуры.
    fn corner_grab(pos: Point, ctx: &ToolCtx<'_>) -> Option<CornerGrab> {
        let (id, prim) = corners::selected_target(ctx)?;
        corners::grab(id, prim, Corners::All, pos, ctx)
    }

    fn on_down(&mut self, p: &PointerEvent, ctx: &ToolCtx<'_>) -> ToolOutput {
        if let Some(grab) = Self::corner_grab(p.pos, ctx) {
            self.gesture = Some(Gesture::Corner { grab, group: next_group() });
            return ToolOutput::default();
        }
        if let Some(grip) = Self::grip_at(p.pos, ctx)
            && let Some(frame) = selection_frame(ctx.doc, ctx.selection)
        {
            let original = snapshot(ctx.doc, ctx.selection);
            let group = next_group();
            self.gesture = Some(match grip {
                Grip::Scale(handle) => Gesture::Scale { handle, frame, original, group },
                Grip::Skew(side) => Gesture::Skew { side, frame, start: p.pos, original, group },
                Grip::Rotate => {
                    let center = rotation_center(ctx.doc, ctx.selection)
                        .unwrap_or_else(|| frame.pose.basis() * frame.rect.center());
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
        let bounds = selection_bounds(ctx.doc, &selection);
        self.gesture = Some(Gesture::Move {
            start: p.pos,
            applied: Vec2::ZERO,
            bounds,
            group: next_group(),
            duplicate: p.mods.alt,
        });
        ToolOutput::select(selection)
    }

    fn on_drag(&mut self, p: &PointerEvent, ctx: &ToolCtx<'_>) -> ToolOutput {
        match &mut self.gesture {
            Some(Gesture::Move { start, applied, bounds, group, duplicate }) => {
                // Выделение берётся на каждом шаге: после Alt-дублирования в нём уже копии.
                let ids: Vec<NodeId> = ctx.selection.iter().copied().filter(|&id| ctx.doc.is_editable(id)).collect();
                let mut total = p.pos - *start;
                if p.mods.shift {
                    // Shift — только по горизонтали или вертикали.
                    total =
                        if total.x.abs() >= total.y.abs() { Vec2::new(total.x, 0.0) } else { Vec2::new(0.0, total.y) };
                }
                self.snaps.clear();
                if let (Some(snapper), Some(b)) = (ctx.snapper(p.mods), *bounds) {
                    let (offset, lines) = snapper.snap_rect(b + total);
                    // При Shift привязка не уводит с выбранной оси.
                    let offset = if p.mods.shift {
                        if total.y == 0.0 { Vec2::new(offset.x, 0.0) } else { Vec2::new(0.0, offset.y) }
                    } else {
                        offset
                    };
                    total += offset;
                    self.snaps = lines;
                }
                let delta = total - *applied;
                if ids.is_empty() || delta.hypot2() == 0.0 {
                    return ToolOutput::default();
                }
                if *duplicate {
                    // Сдвиг этого шага не теряется: `applied` остаётся прежним до следующего движения.
                    *duplicate = false;
                    return ToolOutput { duplicate: Some(*group), ..ToolOutput::default() };
                }
                *applied = total;
                ToolOutput::command(TranslateNodes::new(ids, delta)).grouped(*group)
            }
            Some(Gesture::Marquee { end, .. }) => {
                *end = p.pos;
                ToolOutput::default()
            }
            Some(Gesture::Scale { handle, frame, original, group }) => {
                let pos = match ctx.snapper(p.mods) {
                    Some(snapper) => {
                        let (pos, lines) = snapper.snap_point(p.pos);
                        self.snaps = lines;
                        pos
                    }
                    None => p.pos,
                };
                // рамка тянется вдоль осей объекта, а не холста: повёрнутый не перекашивается
                let uniform = p.mods.shift != ctx.keep_proportions;
                let a = scale_affine(*handle, frame.rect, frame.local(pos), uniform, p.mods.alt);
                transform_snapshot("масштаб", original, frame.in_doc(a))
                    .map_or_else(ToolOutput::default, |cmd| ToolOutput::command(cmd).grouped(*group))
            }
            Some(Gesture::Skew { side, frame, start, original, group }) => {
                let shift = frame.local(p.pos) - frame.local(*start);
                let a = skew_affine(*side, frame, shift, p.mods.shift, p.mods.alt);
                transform_snapshot("наклон", original, frame.in_doc(a))
                    .map_or_else(ToolOutput::default, |cmd| ToolOutput::command(cmd).grouped(*group))
            }
            Some(Gesture::Rotate { center, start, original, group }) => {
                let mut turn = angle(*center, p.pos) - *start;
                if p.mods.shift {
                    // к круглому углу приводится сам объект, а не пройденный поворот
                    let was = original.pose.angle.to_radians();
                    turn = ((was + turn) / ROTATE_SNAP).round() * ROTATE_SNAP - was;
                }
                let a = about(center.to_vec2(), Affine::rotate(turn));
                transform_snapshot("поворот", original, a)
                    .map_or_else(ToolOutput::default, |cmd| ToolOutput::command(cmd).grouped(*group))
            }
            Some(Gesture::Corner { grab, group }) => {
                grab.drag(p.pos, ctx).map_or_else(ToolOutput::default, |cmd| ToolOutput::command(cmd).grouped(*group))
            }
            None => ToolOutput::default(),
        }
    }

    fn on_up(&mut self, ctx: &ToolCtx<'_>) -> ToolOutput {
        self.snaps.clear();
        let Some(Gesture::Marquee { start, end, additive }) = self.gesture.take() else { return ToolOutput::default() };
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
        if Self::corner_grab(pos, ctx).is_some() {
            self.hover = Some(ToolCursor::CornerHandle);
            return;
        }
        self.hover = match Self::grip_at(pos, ctx) {
            Some(Grip::Rotate) => Some(ToolCursor::Rotate),
            Some(Grip::Skew(_)) => Some(ToolCursor::Skew),
            Some(Grip::Scale(dir)) => Some(resize_cursor(dir, ctx)),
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

/// Стрелка вдоль направления, в котором ручка тянет рамку, с её поворотом.
fn resize_cursor(dir: HandleDir, ctx: &ToolCtx<'_>) -> ToolCursor {
    let basis = selection_frame(ctx.doc, ctx.selection).map_or(Affine::IDENTITY, |f| f.pose.basis());
    let along = (basis * Point::new(f64::from(dir.x), f64::from(dir.y))).to_vec2();
    #[allow(clippy::cast_possible_truncation)]
    let eighth = (along.angle() / std::f64::consts::FRAC_PI_4).round() as i64;
    match eighth.rem_euclid(4) {
        0 => ToolCursor::ResizeHorizontal,
        1 => ToolCursor::ResizeNwSe,
        2 => ToolCursor::ResizeVertical,
        _ => ToolCursor::ResizeNeSw,
    }
}

/// Наклон в осях объекта: сторона `side` сдвигается вдоль себя на свою часть `shift`,
/// неподвижна противоположная (с Alt — середина). `snap` — шаг 15°.
fn skew_affine(side: HandleDir, frame: &Frame, shift: Vec2, snap: bool, from_center: bool) -> Affine {
    let anchor = if from_center { frame.rect.center() } else { side.opposite().point(frame.rect) };
    let span = side.point(frame.rect) - anchor;
    let limit = MAX_SKEW.to_radians().tan();
    let round = |k: f64| ((k.atan() / ROTATE_SNAP).round() * ROTATE_SNAP).tan();
    let horizontal = side.x == 0;
    // у верхней и нижней стороны наклон складывается с тем, что уже есть
    let was = if horizontal { -frame.pose.skew.to_radians().tan() } else { 0.0 };
    let k = was + if horizontal { shift.x / span.y } else { shift.y / span.x };
    let k = (if snap { round(k) } else { k }).clamp(-limit, limit) - was;
    let shear = if horizontal { [1.0, 0.0, k, 1.0, 0.0, 0.0] } else { [1.0, k, 0.0, 1.0, 0.0, 0.0] };
    about(anchor.to_vec2(), Affine::new(shear))
}

/// Масштаб за ручку `handle`: неподвижна противоположная ручка (с Alt — центр),
/// с `uniform` пропорции сохраняются: у боковой ручки вторая сторона тянется за первой.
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
    if uniform {
        // у боковой ручки ведёт её ось, а не нетронутая единица на другой
        let k = match (handle.x, handle.y) {
            (_, 0) => sx.abs(),
            (0, _) => sy.abs(),
            _ => sx.abs().max(sy.abs()),
        };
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
        "Клик — выбрать, Shift — добавить/убрать, протяжка — перенести (Alt — копию, Shift — по оси, Ctrl — без привязки) или выбрать рамкой. Стрелки — сдвиг на 1 px (Shift — на 10). Двойной клик — войти в группу. Ручки рамки — размер (Shift — пропорционально, а при включённом замке у «Размера» — свободно, Alt — от центра), за углом — поворот, за стороной — наклон (Shift — шаг 15°, Alt — наклон от центра). Кружки в углах — скругление всех углов (один угол — в «Редакторе точек»). Delete — удалить."
    }

    fn on_event(&mut self, ev: &InputEvent, ctx: &ToolCtx<'_>) -> ToolOutput {
        match ev {
            InputEvent::Down(p) => self.on_down(p, ctx),
            InputEvent::Move { ev: p, pressed: true } => self.on_drag(p, ctx),
            InputEvent::Move { ev: p, pressed: false } => {
                self.on_hover(p.pos, ctx);
                ToolOutput::default()
            }
            InputEvent::Up(_) => self.on_up(ctx),
            InputEvent::Key(ToolKey::Delete | ToolKey::Backspace) => Self::delete(ctx),
            InputEvent::Key(ToolKey::Escape) => {
                self.gesture = None;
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
            let frames = ctx.selection.iter().filter_map(|&id| selection_frame(ctx.doc, &[id]));
            overlay.boxes.extend(frames.map(|f| f.corners()));
        }
        if let Some(frame) = selection_frame(ctx.doc, ctx.selection) {
            overlay.boxes.push(frame.corners());
            let handle = |&d: &HandleDir| OverlayHandle::Transform { pos: frame.point(d), angle: frame.pose.angle };
            overlay.handles.extend(HandleDir::ALL.iter().map(handle));
        }
        if let Some((_, prim)) = corners::selected_target(ctx) {
            overlay.handles.extend(corners::handles(prim, Corners::All, ctx));
        }
        if let Some(Gesture::Marquee { start, end, .. }) = self.gesture {
            overlay.marquee = Some(Rect::from_points(start, end));
        }
        if self.gesture.is_some() {
            overlay.snaps.clone_from(&self.snaps);
        }
        overlay
    }

    fn finish(&mut self, _ctx: &ToolCtx<'_>) -> ToolOutput {
        self.gesture = None;
        ToolOutput::default()
    }

    fn cancel(&mut self) {
        self.gesture = None;
        self.snaps.clear();
    }

    fn is_active(&self) -> bool {
        self.gesture.is_some()
    }

    fn cursor(&self) -> Option<ToolCursor> {
        match &self.gesture {
            // стрелка — та же, что была над ручкой до нажатия
            Some(Gesture::Scale { .. }) => self.hover,
            Some(Gesture::Skew { .. }) => Some(ToolCursor::Skew),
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
    use ud_model::Pose;

    #[test]
    fn corner_scale_keeps_opposite_corner() {
        let bounds = Rect::new(0.0, 0.0, 10.0, 20.0);
        let a = scale_affine(HandleDir { x: 1, y: 1 }, bounds, Point::new(20.0, 30.0), false, false);
        assert!((a * Point::ZERO - Point::ZERO).hypot() < 1e-9);
        assert!((a * Point::new(10.0, 20.0) - Point::new(20.0, 30.0)).hypot() < 1e-9);
    }

    #[test]
    fn uniform_edge_scales_both_axes() {
        let bounds = Rect::new(0.0, 0.0, 10.0, 20.0);
        // Вправо вдвое и влево вдвое меньше: высота следует, середина левого края на месте.
        for (to, k) in [(20.0, 2.0), (5.0, 0.5)] {
            let a = scale_affine(HandleDir { x: 1, y: 0 }, bounds, Point::new(to, 99.0), true, false);
            assert!((a * Point::new(0.0, 10.0) - Point::new(0.0, 10.0)).hypot() < 1e-9);
            assert!((a * Point::new(10.0, 20.0) - Point::new(to, 10.0 + 10.0 * k)).hypot() < 1e-9);
        }
        let a = scale_affine(HandleDir { x: 0, y: 1 }, bounds, Point::new(99.0, 10.0), true, false);
        assert!((a * Point::new(10.0, 20.0) - Point::new(7.5, 10.0)).hypot() < 1e-9);
    }

    #[test]
    fn shift_keeps_proportions_and_edge_scales_one_axis() {
        let bounds = Rect::new(0.0, 0.0, 10.0, 10.0);
        let a = scale_affine(HandleDir { x: 1, y: 1 }, bounds, Point::new(30.0, 15.0), true, false);
        assert!((a * Point::new(10.0, 10.0) - Point::new(30.0, 30.0)).hypot() < 1e-9);
        let a = scale_affine(HandleDir { x: 1, y: 0 }, bounds, Point::new(20.0, 99.0), false, false);
        assert!((a * Point::new(10.0, 10.0) - Point::new(20.0, 10.0)).hypot() < 1e-9);
    }

    #[test]
    fn skew_moves_one_side_and_keeps_the_other() {
        let frame = Frame { pose: Pose::default(), rect: Rect::new(0.0, 0.0, 10.0, 20.0) };
        let top = HandleDir { x: 0, y: -1 };
        let a = skew_affine(top, &frame, Vec2::new(5.0, 99.0), false, false);
        assert!((a * Point::new(10.0, 20.0) - Point::new(10.0, 20.0)).hypot() < 1e-9);
        assert!((a * Point::new(0.0, 0.0) - Point::new(5.0, 0.0)).hypot() < 1e-9);
        assert!(frame.pose.after(a).skew > 0.0, "верх вправо — плюс");
        let right = HandleDir { x: 1, y: 0 };
        let a = skew_affine(right, &frame, Vec2::new(99.0, 3.0), false, true);
        assert!((a * Point::new(10.0, 0.0) - Point::new(10.0, 3.0)).hypot() < 1e-9);
        assert!((a * Point::new(0.0, 0.0) - Point::new(0.0, -3.0)).hypot() < 1e-9);
        // с Shift и у уже наклонённой фигуры итоговый наклон круглый
        let leaned = Frame { pose: Pose { angle: 30.0, skew: 7.0 }, ..frame };
        let a = skew_affine(top, &leaned, Vec2::new(3.0, 0.0), true, false);
        assert!((leaned.pose.after(leaned.in_doc(a)).skew - 15.0).abs() < 1e-6);
    }
}
