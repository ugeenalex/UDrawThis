//! Инструмент «Градиент»: ось градиента прямо на фигуре, как в Illustrator.
//!
//! Кружок в начале оси двигает весь градиент, квадрат в конце задаёт длину и
//! угол (Shift — шаг 15°). Опорные точки висят под осью: их тянут вдоль оси,
//! щелчок по оси добавляет точку, точка, утянутая далеко от оси, удаляется.
//! Протяжка по фигуре задаёт новую ось всем выделенным фигурам.

use crate::hit::{shape_at, shape_at_interior};
use crate::select::HIT_TOLERANCE_PX;
use crate::{InputEvent, Overlay, PointerEvent, Tool, ToolCtx, ToolCursor, ToolKey, ToolOutput, next_group};
use kurbo::{Line, ParamCurveNearest, Point, Vec2};
use ud_model::command::SetStyle;
use ud_model::{Command, Gradient, GradientKind, GroupKey, NodeId, Paint, PaintTarget, Rgba, Style};

/// Насколько опорные точки отстоят от оси, экранные пиксели.
pub const STOP_OFFSET_PX: f64 = 16.0;
/// Радиус захвата ручки, экранные пиксели.
const GRAB_PX: f64 = 8.0;
/// Точку, утянутую от оси дальше, удаляют, экранные пиксели.
const REMOVE_PX: f64 = 48.0;
/// Сдвиг меньше порога — щелчок, экранные пиксели.
const DRAG_THRESHOLD_PX: f64 = 2.0;
/// Шаг угла с Shift, градусы.
const ANGLE_SNAP_DEG: f64 = 15.0;

/// Часть оси градиента под курсором.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GradientPart {
    Start,
    End,
    Stop(usize),
    /// Сама ось или полоса точек: щелчок добавляет точку.
    Axis,
}

/// Опорная точка на холсте: маркер под осью и его место на оси.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct StopMarker {
    pub anchor: Point,
    pub marker: Point,
    pub color: Rgba,
    pub active: bool,
}

/// Что рисовать поверх холста.
#[derive(Clone, Debug, PartialEq)]
pub struct GradientOverlay {
    pub start: Point,
    pub end: Point,
    pub stops: Vec<StopMarker>,
    pub hover: Option<GradientPart>,
}

#[derive(Clone, Debug)]
enum DragKind {
    /// Ручка оси фигуры `id`; `origin` — градиент на момент нажатия.
    Part { id: NodeId, part: GradientPart, origin: Gradient },
    /// Новая ось от точки нажатия для фигур `ids`.
    Vector { ids: Vec<NodeId> },
}

#[derive(Debug)]
struct Drag {
    kind: DragKind,
    start: Point,
    group: GroupKey,
    moved: bool,
}

#[derive(Debug, Default)]
pub struct GradientTool {
    target: PaintTarget,
    active_stop: Option<usize>,
    hover: Option<GradientPart>,
    drag: Option<Drag>,
}

impl GradientTool {
    /// Какую краску правит инструмент (как квадраты цвета: заливку или обводку).
    pub const fn set_target(&mut self, target: PaintTarget) {
        self.target = target;
    }

    /// Выбранная опорная точка: её цвет и положение правит панель «Градиент».
    #[must_use]
    pub const fn active_stop(&self) -> Option<usize> {
        self.active_stop
    }

    pub const fn set_active_stop(&mut self, stop: Option<usize>) {
        self.active_stop = stop;
    }

    /// Фигура с градиентом, ось которой показана: первая такая в выделении.
    fn subject(&self, ctx: &ToolCtx<'_>) -> Option<(NodeId, Gradient)> {
        ctx.selected_shapes().into_iter().find_map(|id| {
            if !ctx.doc.is_editable(id) {
                return None;
            }
            Some((id, self.target.gradient(ctx.doc.shape(id)?.1)?.clone()))
        })
    }

    fn on_down(&mut self, p: &PointerEvent, ctx: &ToolCtx<'_>) -> ToolOutput {
        let group = next_group();
        if let Some((id, gradient)) = self.subject(ctx)
            && let Some(part) = hit(&gradient, ctx, p.pos)
        {
            let mut out = ToolOutput::default();
            let (part, origin) = if part == GradientPart::Axis {
                // Новая точка сразу захватывается: её можно тянуть, не отпуская кнопку.
                let mut added = gradient;
                let index = added.insert_stop(added.offset_at_axis(added.project(p.pos)));
                out = self.set_gradient(ctx, id, added.clone()).grouped(group);
                (GradientPart::Stop(index), added)
            } else {
                (part, gradient)
            };
            if let GradientPart::Stop(i) = part {
                self.active_stop = Some(i);
            }
            self.drag = Some(Drag { kind: DragKind::Part { id, part, origin }, start: p.pos, group, moved: false });
            return out;
        }
        let tol = ctx.screen_px(HIT_TOLERANCE_PX);
        let editable = |id: &NodeId| ctx.doc.is_editable(*id);
        let scope = ctx.isolation;
        let under = shape_at(ctx.doc, scope, p.pos, tol)
            .or_else(|| shape_at_interior(ctx.doc, scope, p.pos, tol))
            .map(|hit| ctx.object_of(hit));
        let selected = || ctx.selected_shapes().into_iter().filter(editable).collect();
        let (ids, out) = match under {
            Some(hit) if !ctx.selection.contains(&hit) => (ctx.doc.shapes_in(hit), ToolOutput::select(vec![hit])),
            Some(_) => (selected(), ToolOutput::default()),
            None if ctx.selection.is_empty() => return ToolOutput::default(),
            None => (selected(), ToolOutput::default()),
        };
        self.active_stop = None;
        self.drag = Some(Drag { kind: DragKind::Vector { ids }, start: p.pos, group, moved: false });
        out
    }

    fn on_drag(&mut self, p: &PointerEvent, ctx: &ToolCtx<'_>) -> ToolOutput {
        let Some(drag) = &mut self.drag else { return ToolOutput::default() };
        if !drag.moved && (p.pos - drag.start).hypot() < ctx.screen_px(DRAG_THRESHOLD_PX) {
            return ToolOutput::default();
        }
        drag.moved = true;
        let group = drag.group;
        match drag.kind.clone() {
            DragKind::Part { id, part, origin } => {
                let (gradient, stop) = dragged(&origin, part, drag.start, p, ctx);
                if let GradientPart::Stop(_) = part {
                    self.active_stop = stop;
                }
                self.set_gradient(ctx, id, gradient).grouped(group)
            }
            DragKind::Vector { ids } => {
                let end = snapped(drag.start, p.pos, p.mods.shift);
                if (end - drag.start).hypot() < ctx.screen_px(DRAG_THRESHOLD_PX) {
                    return ToolOutput::default();
                }
                let start = drag.start;
                let commands = ids
                    .iter()
                    .filter_map(|&id| {
                        let (_, style) = ctx.doc.shape(id)?;
                        let paint = self.target.paint(style);
                        let kind = paint.and_then(Paint::gradient).map_or(GradientKind::Linear, |g| g.kind);
                        let stops = Gradient::seed_stops(paint, fallback_color(ctx, self.target));
                        let gradient = Gradient { kind, stops, start, end };
                        restyled(style, self.target, gradient)
                            .map(|s| Box::new(SetStyle::new(id, s)) as Box<dyn Command>)
                    })
                    .collect();
                ToolOutput { commands, group: Some(group), ..ToolOutput::default() }
            }
        }
    }

    /// Команда, ставящая градиент цели фигуры.
    fn set_gradient(&self, ctx: &ToolCtx<'_>, id: NodeId, gradient: Gradient) -> ToolOutput {
        let Some((_, style)) = ctx.doc.shape(id) else { return ToolOutput::default() };
        restyled(style, self.target, gradient)
            .map_or_else(ToolOutput::default, |s| ToolOutput::command(SetStyle::new(id, s)))
    }

    fn delete_active(&mut self, ctx: &ToolCtx<'_>) -> ToolOutput {
        let (Some((id, mut gradient)), Some(i)) = (self.subject(ctx), self.active_stop) else {
            return ToolOutput::default();
        };
        if !gradient.remove_stop(i) {
            return ToolOutput::status("В градиенте должно быть не меньше двух точек");
        }
        self.active_stop = None;
        self.set_gradient(ctx, id, gradient)
    }
}

/// Цвет, из которого делается градиент у фигуры без краски.
fn fallback_color(ctx: &ToolCtx<'_>, target: PaintTarget) -> Rgba {
    target.paint(&ctx.style).and_then(Paint::preview_color).unwrap_or(Rgba::BLACK)
}

/// Стиль с новым градиентом цели; `None` — фигура не изменилась или у неё нет обводки.
fn restyled(style: &Style, target: PaintTarget, gradient: Gradient) -> Option<Style> {
    let mut new = style.clone();
    let paint = Paint::Gradient(gradient);
    match target.paint_mut(&mut new) {
        Some(slot) => *slot = paint,
        None if target == PaintTarget::Fill => new.fill = Some(paint),
        None => return None,
    }
    (new != *style).then_some(new)
}

/// Угол (в градусах), округлённый до шага 15° — для Shift на холсте и в панели.
#[must_use]
pub fn snap_angle_deg(deg: f64) -> f64 {
    (deg / ANGLE_SNAP_DEG).round() * ANGLE_SNAP_DEG
}

/// Конец оси с шагом угла 15° при Shift.
fn snapped(start: Point, pos: Point, shift: bool) -> Point {
    let v = pos - start;
    if !shift || v.hypot() < 1e-9 {
        return pos;
    }
    start + Vec2::from_angle(snap_angle_deg(v.angle().to_degrees()).to_radians()) * v.hypot()
}

/// Градиент после перетаскивания части оси и новый индекс тянутой точки
/// (`None` — точку утянули от оси, и она удалена).
fn dragged(
    origin: &Gradient,
    part: GradientPart,
    start: Point,
    p: &PointerEvent,
    ctx: &ToolCtx<'_>,
) -> (Gradient, Option<usize>) {
    let mut g = origin.clone();
    match part {
        GradientPart::Start => {
            let delta = p.pos - start;
            g.start += delta;
            g.end += delta;
            (g, None)
        }
        GradientPart::End => {
            g.end = snapped(g.start, p.pos, p.mods.shift);
            (g, None)
        }
        GradientPart::Stop(i) => {
            let axis = Line::new(g.start, g.end);
            let away = axis.nearest(p.pos, 1e-6).distance_sq.sqrt();
            if away > ctx.screen_px(REMOVE_PX) && g.remove_stop(i) {
                return (g, None);
            }
            let index = g.move_stop(i, g.offset_at_axis(g.project(p.pos)));
            (g, Some(index))
        }
        GradientPart::Axis => (g, None),
    }
}

/// Нормаль к оси, по которую сторону висят опорные точки.
fn normal(g: &Gradient) -> Vec2 {
    let axis = g.end - g.start;
    if axis.hypot() < 1e-9 {
        return Vec2::new(0.0, 1.0);
    }
    let dir = axis.normalize();
    Vec2::new(-dir.y, dir.x)
}

/// Маркеры опорных точек в координатах документа.
fn markers(g: &Gradient, ctx: &ToolCtx<'_>, active: Option<usize>) -> Vec<StopMarker> {
    let shift = normal(g) * ctx.screen_px(STOP_OFFSET_PX);
    g.stops
        .iter()
        .enumerate()
        .map(|(i, stop)| {
            let anchor = g.axis_point(g.axis_t(stop.offset));
            StopMarker { anchor, marker: anchor + shift, color: stop.color, active: active == Some(i) }
        })
        .collect()
}

/// Часть оси под курсором: сначала точки, затем концы, затем сама ось и полоса точек.
fn hit(g: &Gradient, ctx: &ToolCtx<'_>, pos: Point) -> Option<GradientPart> {
    let grab = ctx.screen_px(GRAB_PX);
    let near = |p: Point| p.distance(pos) <= grab;
    let stops = markers(g, ctx, None);
    if let Some(i) = stops.iter().rposition(|m| near(m.marker)) {
        return Some(GradientPart::Stop(i));
    }
    if near(g.end) {
        return Some(GradientPart::End);
    }
    if near(g.start) {
        return Some(GradientPart::Start);
    }
    let shift = normal(g) * ctx.screen_px(STOP_OFFSET_PX);
    let lanes = [Line::new(g.start, g.end), Line::new(g.start + shift, g.end + shift)];
    let tol = ctx.screen_px(HIT_TOLERANCE_PX);
    let t = g.project(pos);
    let along = (0.0..=g.axis_t(1.0)).contains(&t);
    (along && lanes.iter().any(|l| l.nearest(pos, 1e-6).distance_sq <= tol * tol)).then_some(GradientPart::Axis)
}

impl Tool for GradientTool {
    fn name(&self) -> &'static str {
        "Градиент"
    }

    fn hint(&self) -> &'static str {
        "Протяжка по фигуре — новая ось градиента (Shift — шаг 15°). Кружок двигает градиент, квадрат — длина и угол. Щелчок по оси — новая точка, точку тяните вдоль оси или прочь, чтобы удалить."
    }

    fn on_event(&mut self, ev: &InputEvent, ctx: &ToolCtx<'_>) -> ToolOutput {
        match ev {
            InputEvent::Down(p) => self.on_down(p, ctx),
            InputEvent::Move { ev: p, pressed: true } => self.on_drag(p, ctx),
            InputEvent::Move { ev: p, pressed: false } => {
                self.hover = self.subject(ctx).and_then(|(_, g)| hit(&g, ctx, p.pos));
                ToolOutput::default()
            }
            InputEvent::Up(_) => {
                self.drag = None;
                ToolOutput::default()
            }
            InputEvent::Key(ToolKey::Delete | ToolKey::Backspace) => self.delete_active(ctx),
            InputEvent::Key(ToolKey::Escape) => {
                self.cancel();
                ToolOutput::default()
            }
            InputEvent::Key(_) => ToolOutput::default(),
        }
    }

    fn overlay(&self, ctx: &ToolCtx<'_>) -> Overlay {
        let Some((id, g)) = self.subject(ctx) else { return Overlay::default() };
        let mut overlay = Overlay::default();
        if g.kind == GradientKind::Radial {
            let circle = kurbo::Circle::new(g.start, g.start.distance(g.end));
            overlay.guides.push(kurbo::Shape::to_path(&circle, 0.1));
        }
        if let Some((geometry, _)) = ctx.doc.shape(id) {
            overlay.boxes.push(kurbo::Shape::bounding_box(&geometry.to_bezpath()));
        }
        overlay.gradient = Some(GradientOverlay {
            start: g.start,
            end: g.end,
            stops: markers(&g, ctx, self.active_stop),
            hover: self.hover,
        });
        overlay
    }

    fn finish(&mut self, _ctx: &ToolCtx<'_>) -> ToolOutput {
        self.drag = None;
        ToolOutput::default()
    }

    fn cancel(&mut self) {
        self.drag = None;
        self.active_stop = None;
    }

    fn is_active(&self) -> bool {
        self.drag.is_some()
    }

    fn cursor(&self) -> Option<ToolCursor> {
        match self.hover? {
            GradientPart::Axis => Some(ToolCursor::AddNode),
            _ => Some(ToolCursor::GradientHandle),
        }
    }

    fn wants_keys(&self) -> bool {
        self.active_stop.is_some() || self.is_active()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Modifiers, ShapeParams};

    fn ctx_with<'a>(doc: &'a ud_model::Document, selection: &'a [NodeId]) -> ToolCtx<'a> {
        ToolCtx {
            doc,
            layer: None,
            style: Style::default(),
            zoom: 1.0,
            smoothing: 0.0,
            selection,
            isolation: None,
            merged: false,
            keep_proportions: false,
            shape: ShapeParams::default(),
            corner: None,
            snap: None,
        }
    }

    fn gradient() -> Gradient {
        Gradient {
            kind: GradientKind::Linear,
            stops: Gradient::two_stops(Rgba::BLACK, Rgba::WHITE),
            start: Point::new(0.0, 0.0),
            end: Point::new(100.0, 0.0),
        }
    }

    fn pointer(x: f64, y: f64) -> PointerEvent {
        PointerEvent { pos: Point::new(x, y), pressure: 1.0, time: 0.0, mods: Modifiers::default() }
    }

    #[test]
    fn hit_finds_stops_ends_and_axis() {
        let doc = ud_model::Document::default();
        let ctx = ctx_with(&doc, &[]);
        let g = gradient();
        // Точки висят под осью (ось слева направо, y вниз).
        assert_eq!(hit(&g, &ctx, Point::new(0.0, STOP_OFFSET_PX)), Some(GradientPart::Stop(0)));
        assert_eq!(hit(&g, &ctx, Point::new(100.0, 1.0)), Some(GradientPart::End));
        assert_eq!(hit(&g, &ctx, Point::new(0.0, -2.0)), Some(GradientPart::Start));
        assert_eq!(hit(&g, &ctx, Point::new(50.0, 1.0)), Some(GradientPart::Axis));
        assert_eq!(hit(&g, &ctx, Point::new(50.0, 40.0)), None);
    }

    #[test]
    fn dragging_moves_rotates_and_removes() {
        let doc = ud_model::Document::default();
        let ctx = ctx_with(&doc, &[]);
        let mut g = gradient();
        g.insert_stop(0.5);
        let start = Point::new(0.0, 0.0);
        let (moved, _) = dragged(&g, GradientPart::Start, start, &pointer(10.0, 5.0), &ctx);
        assert_eq!((moved.start, moved.end), (Point::new(10.0, 5.0), Point::new(110.0, 5.0)));

        let mut shift = pointer(70.0, 72.0);
        shift.mods.shift = true;
        let (rotated, _) = dragged(&g, GradientPart::End, start, &shift, &ctx);
        assert!((rotated.angle_deg() - 45.0).abs() < 1e-9, "Shift — шаг 15°");

        let (slid, index) = dragged(&g, GradientPart::Stop(1), start, &pointer(90.0, 10.0), &ctx);
        assert_eq!(index, Some(1));
        assert!((slid.stops[1].offset - 0.9).abs() < 1e-6);

        let (removed, index) = dragged(&g, GradientPart::Stop(1), start, &pointer(50.0, 200.0), &ctx);
        assert_eq!((removed.stops.len(), index), (2, None));
    }
}
