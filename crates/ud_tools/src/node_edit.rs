use crate::corners::{self, CornerGrab, Corners};
use crate::hit::shape_at;
use crate::path_edit::{self, PathEditError};
use crate::quick_nodes::{self, QuickAction, QuickHit};
use crate::select::HIT_TOLERANCE_PX;
use crate::{
    InputEvent, Overlay, OverlayHandle, PointerEvent, Tool, ToolCtx, ToolCursor, ToolKey, ToolOutput, next_group,
};
use kurbo::{BezPath, Point, Vec2};
use ud_model::command::SetGeometry;
use ud_model::{BezierNode, BezierPath, Geometry, GroupKey, NodeId, NodeType, Primitive};

/// Радиус захвата узла или ручки, экранные пиксели.
const GRAB_RADIUS_PX: f64 = 7.0;
/// Сдвиг меньше порога — клик, а не перетаскивание, экранные пиксели.
const DRAG_THRESHOLD_PX: f64 = 1.5;

/// Что именно тянут.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Grab {
    Node(usize),
    HandleIn(usize),
    HandleOut(usize),
}

#[derive(Debug)]
struct Drag {
    grab: Grab,
    start: Point,
    /// Геометрия на момент нажатия: смещение считается от неё, без накопления ошибки.
    origin: Geometry,
    group: GroupKey,
    moved: bool,
    toggle_on_click: bool,
}

/// Редактор точек: узлы и ручки Безье, контрольные точки B-сплайна.
/// Штрих карандаша и примитив при первой правке становятся контуром Безье.
#[derive(Debug, Default)]
pub struct NodeTool {
    target: Option<NodeId>,
    /// Выбранные узлы; последний — основной (у него видны ручки).
    selected: Vec<usize>,
    drag: Option<Drag>,
    /// Что сделает щелчок с Alt под курсором: для значка «+» / «−».
    hover: Option<QuickAction>,
    /// Протяжка точки скругления выбранной вершины живого примитива.
    corner_drag: Option<(CornerGrab, GroupKey)>,
}

impl NodeTool {
    fn target_id(&self, ctx: &ToolCtx<'_>) -> Option<NodeId> {
        let shapes = ctx.selected_shapes();
        let id = self.target.filter(|id| shapes.contains(id)).or_else(|| shapes.first().copied())?;
        ctx.doc.is_editable(id).then_some(id)
    }

    /// Редактируемая фигура: последняя выбранная этим инструментом или первая из выделения.
    fn target(&self, ctx: &ToolCtx<'_>) -> Option<(NodeId, Geometry)> {
        let id = self.target_id(ctx)?;
        Some((id, ctx.doc.shape(id)?.0.to_editable()))
    }

    /// Живой прямоугольник или многоугольник: вместо узлов Безье — его вершины,
    /// у выбранной вершины — точка скругления этого угла.
    fn live<'a>(&self, ctx: &ToolCtx<'a>) -> Option<(NodeId, &'a Primitive)> {
        let id = self.target_id(ctx)?;
        corners::live_primitive(ctx, id).map(|prim| (id, prim))
    }

    /// Выбранная вершина живого примитива.
    fn picked(ctx: &ToolCtx<'_>, id: NodeId) -> Option<usize> {
        ctx.corner.filter(|&(c, _)| c == id).map(|(_, i)| i)
    }

    /// Нажатие на живом примитиве: точка скругления выбранной вершины или сама вершина.
    /// Вершина выбирается щелчком; протяжка острой вершины превращает фигуру в контур
    /// и двигает узел, как раньше.
    fn on_down_live(&mut self, p: &PointerEvent, ctx: &ToolCtx<'_>) -> Option<ToolOutput> {
        let (id, prim) = self.live(ctx)?;
        if let Some(i) = Self::picked(ctx, id)
            && let Some(grab) = corners::grab(id, prim, Corners::One(i), p.pos, ctx)
        {
            self.target = Some(id);
            self.corner_drag = Some((grab, next_group()));
            return Some(ToolOutput::default());
        }
        if p.mods.alt {
            return None;
        }
        let radius = ctx.screen_px(GRAB_RADIUS_PX);
        let vertex = prim.vertices().iter().rposition(|v| v.distance(p.pos) <= radius)?;
        self.target = Some(id);
        self.selected.clear();
        let editable = Geometry::Primitive(prim.clone()).to_editable();
        if let Geometry::Bezier(path) = &editable
            && let Some(node) = path.nodes.iter().rposition(|n| n.pos.distance(p.pos) <= radius)
        {
            self.selected.push(node);
            self.drag = Some(Drag {
                grab: Grab::Node(node),
                start: p.pos,
                origin: editable,
                group: next_group(),
                moved: false,
                toggle_on_click: false,
            });
        }
        Some(ToolOutput { corner: Some(Some((id, vertex))), ..ToolOutput::default() })
    }

    fn grab_at(&self, geometry: &Geometry, pos: Point, radius: f64) -> Option<Grab> {
        let near = |p: Point| p.distance(pos) <= radius;
        match geometry {
            Geometry::Bezier(path) => {
                // Ручки видны у выбранного узла и соседей — их проверяем первыми.
                let handles = self.visible_handle_nodes(path);
                let handle = handles.iter().find_map(|&i| {
                    let n = &path.nodes[i];
                    if n.handle_out != Vec2::ZERO && near(n.out_point()) {
                        Some(Grab::HandleOut(i))
                    } else if n.handle_in != Vec2::ZERO && near(n.in_point()) {
                        Some(Grab::HandleIn(i))
                    } else {
                        None
                    }
                });
                handle.or_else(|| path.nodes.iter().rposition(|n| near(n.pos)).map(Grab::Node))
            }
            Geometry::BSpline(spline) => spline.ctrl.iter().rposition(|&p| near(p)).map(Grab::Node),
            Geometry::Freehand { .. } | Geometry::Primitive(_) | Geometry::Compound(_) => None,
        }
    }

    fn visible_handle_nodes(&self, path: &BezierPath) -> Vec<usize> {
        let Some(i) = self.primary().filter(|&i| i < path.nodes.len()) else { return Vec::new() };
        let n = path.nodes.len();
        let mut out = vec![i];
        if i > 0 || path.closed {
            out.push((i + n - 1) % n);
        }
        if i + 1 < n || path.closed {
            out.push((i + 1) % n);
        }
        out.dedup();
        out
    }

    fn on_down(&mut self, p: &PointerEvent, ctx: &ToolCtx<'_>) -> ToolOutput {
        if let Some(out) = self.on_down_live(p, ctx) {
            return out;
        }
        let radius = ctx.screen_px(GRAB_RADIUS_PX);
        let target = self.target(ctx);
        // У живого примитива узлы Безье скрыты: тянуть можно только вершины (выше).
        let live = self.live(ctx).is_some();
        let grab = target.as_ref().filter(|_| !live).and_then(|(_, geometry)| self.grab_at(geometry, p.pos, radius));
        // Alt над контуром добавляет точку, над узлом удаляет; ручка с Alt тянется с изломом.
        if p.mods.alt
            && !matches!(grab, Some(Grab::HandleIn(_) | Grab::HandleOut(_)))
            && let Some(hit) = quick_nodes::probe(ctx, p.pos)
        {
            return self.quick_edit(hit, ctx, p.pos);
        }
        if let (Some((id, geometry)), Some(grab)) = (target, grab) {
            if let Grab::Node(i) = grab {
                // Shift добавляет узел к выбранным (для соединения двух узлов).
                if !p.mods.shift {
                    self.selected.clear();
                }
                self.selected.retain(|&k| k != i);
                self.selected.push(i);
            }
            self.target = Some(id);
            self.drag = Some(Drag {
                grab,
                start: p.pos,
                origin: geometry,
                group: next_group(),
                moved: false,
                toggle_on_click: p.mods.ctrl && matches!(grab, Grab::Node(_)),
            });
            return ToolOutput::default();
        }
        self.selected.clear();
        let mut out = match shape_at(ctx.doc, ctx.isolation, p.pos, ctx.screen_px(HIT_TOLERANCE_PX)) {
            Some(hit) => {
                self.target = Some(hit);
                ToolOutput::select(vec![hit])
            }
            None => {
                self.target = None;
                ToolOutput::select(Vec::new())
            }
        };
        if ctx.corner.is_some() {
            out.corner = Some(None);
        }
        out
    }

    /// Точка добавлена или удалена щелчком с Alt; правленая фигура становится редактируемой.
    fn quick_edit(&mut self, hit: QuickHit, ctx: &ToolCtx<'_>, pos: Point) -> ToolOutput {
        let id = hit.id;
        match hit.edit(pos) {
            Ok((geometry, added)) => {
                self.target = Some(id);
                self.selected = added.into_iter().collect();
                self.hover = None;
                let mut out = ToolOutput::command(SetGeometry::new(id, geometry));
                if !ctx.selection.contains(&id) {
                    out.select = Some(vec![id]);
                }
                out
            }
            Err(err) => ToolOutput::status(err.message()),
        }
    }

    /// Значок у курсора обновляется при движении и при нажатии или отпускании Alt.
    fn update_hover(&mut self, p: &PointerEvent, ctx: &ToolCtx<'_>) {
        self.hover = p.mods.alt.then(|| quick_nodes::probe(ctx, p.pos)).flatten().map(|hit| hit.action);
    }

    fn on_drag(&mut self, p: &PointerEvent, ctx: &ToolCtx<'_>) -> ToolOutput {
        if let Some((grab, group)) = &self.corner_drag {
            return grab
                .drag(p.pos, ctx)
                .map_or_else(ToolOutput::default, |cmd| ToolOutput::command(cmd).grouped(*group));
        }
        let (Some(drag), Some(id)) = (&mut self.drag, self.target) else { return ToolOutput::default() };
        let delta = p.pos - drag.start;
        if !drag.moved && delta.hypot() < ctx.screen_px(DRAG_THRESHOLD_PX) {
            return ToolOutput::default();
        }
        drag.moved = true;
        let geometry = moved(drag.origin.clone(), drag.grab, delta, p.mods.alt);
        ToolOutput::command(SetGeometry::new(id, geometry)).grouped(drag.group)
    }

    fn on_up(&mut self) -> ToolOutput {
        if self.corner_drag.take().is_some() {
            return ToolOutput::default();
        }
        let Some(drag) = self.drag.take() else { return ToolOutput::default() };
        match (drag.moved, drag.toggle_on_click, drag.grab, self.target) {
            (false, true, Grab::Node(i), Some(id)) => match drag.origin {
                Geometry::Bezier(mut path) => {
                    toggle_node_type(&mut path, i);
                    ToolOutput::command(SetGeometry::new(id, Geometry::Bezier(path)))
                }
                _ => ToolOutput::default(),
            },
            _ => ToolOutput::default(),
        }
    }

    fn primary(&self) -> Option<usize> {
        self.selected.last().copied()
    }

    fn delete_selected(&mut self, ctx: &ToolCtx<'_>) -> ToolOutput {
        let Some((id, geometry)) = self.target(ctx) else { return ToolOutput::default() };
        if self.selected.is_empty() {
            return ToolOutput::default();
        }
        match path_edit::remove_nodes(&geometry, &self.selected) {
            Ok(geometry) => {
                self.selected.clear();
                ToolOutput::command(SetGeometry::new(id, geometry))
            }
            Err(err) => ToolOutput::status(err.message()),
        }
    }

    /// Ножницы: разрезать контур в основном выбранном узле.
    fn split_selected(&mut self, ctx: &ToolCtx<'_>) -> ToolOutput {
        let (Some((id, _)), Some(i)) = (self.target(ctx), self.primary()) else {
            return ToolOutput::status(PathEditError::NoNode.message());
        };
        match path_edit::split_commands(ctx.doc, id, i) {
            Ok(commands) => {
                self.selected.clear();
                ToolOutput { commands, ..ToolOutput::default() }
            }
            Err(err) => ToolOutput::status(err.message()),
        }
    }

    /// Два выбранных узла сливаются в один; без них — соединяются два выделенных контура.
    fn join_selected(&mut self, ctx: &ToolCtx<'_>) -> ToolOutput {
        let result = match (self.target(ctx), &self.selected[..]) {
            (Some((id, geometry)), &[.., i, j]) => path_edit::merge(&geometry, i, j).map(|(geometry, index)| {
                self.selected = vec![index];
                vec![Box::new(SetGeometry::new(id, geometry)) as Box<dyn ud_model::Command>]
            }),
            _ => path_edit::join_commands(ctx.doc, ctx.selection).inspect(|_| self.selected.clear()),
        };
        match result {
            Ok(commands) => ToolOutput { commands, ..ToolOutput::default() },
            Err(err) => ToolOutput::status(err.message()),
        }
    }
}

/// Новая геометрия после сдвига захваченного элемента на `delta`.
fn moved(geometry: Geometry, grab: Grab, delta: Vec2, alt: bool) -> Geometry {
    match geometry {
        Geometry::Bezier(mut path) => {
            match grab {
                Grab::Node(i) => path.nodes[i].pos += delta,
                Grab::HandleOut(i) => move_handle(&mut path.nodes[i], true, delta, alt),
                Grab::HandleIn(i) => move_handle(&mut path.nodes[i], false, delta, alt),
            }
            Geometry::Bezier(path)
        }
        Geometry::BSpline(mut spline) => {
            if let Grab::Node(i) = grab {
                spline.ctrl[i] += delta;
            }
            Geometry::BSpline(spline)
        }
        other => other,
    }
}

/// Гладкий узел держит ручки на одной прямой (длина второй сохраняется);
/// Alt ломает узел.
fn move_handle(node: &mut BezierNode, out: bool, delta: Vec2, alt: bool) {
    let (moved, other) =
        if out { (&mut node.handle_out, &mut node.handle_in) } else { (&mut node.handle_in, &mut node.handle_out) };
    *moved += delta;
    if alt {
        node.kind = NodeType::Corner;
    } else if node.kind == NodeType::Smooth && moved.hypot() > 1e-9 {
        *other = -moved.normalize() * other.hypot();
    }
}

/// Угол ↔ гладкий. Гладкий получает ручки вдоль касательной к соседям.
fn toggle_node_type(path: &mut BezierPath, i: usize) {
    let n = path.nodes.len();
    let prev = (i > 0 || path.closed).then(|| path.nodes[(i + n - 1) % n].pos);
    let next = (i + 1 < n || path.closed).then(|| path.nodes[(i + 1) % n].pos);
    let node = &mut path.nodes[i];
    if node.kind == NodeType::Smooth {
        node.kind = NodeType::Corner;
        node.handle_in = Vec2::ZERO;
        node.handle_out = Vec2::ZERO;
        return;
    }
    let pos = node.pos;
    let dir = match (prev, next) {
        (Some(a), Some(b)) => b - a,
        (None, Some(b)) => b - pos,
        (Some(a), None) => pos - a,
        (None, None) => return,
    };
    if dir.hypot() < 1e-9 {
        return;
    }
    let dir = dir.normalize();
    node.kind = NodeType::Smooth;
    node.handle_in = -dir * prev.map_or(0.0, |a| a.distance(pos) / 3.0);
    node.handle_out = dir * next.map_or(0.0, |b| b.distance(pos) / 3.0);
}

impl Tool for NodeTool {
    fn name(&self) -> &'static str {
        "Узлы"
    }

    fn hint(&self) -> &'static str {
        "Тяните узлы и ручки (Alt — излом). Alt+клик по контуру — новый узел, Alt+клик по узлу — удалить его, Ctrl+клик — угол/гладкий, Shift+клик — ещё узел, Delete — удалить выбранные, C — разрезать в узле, Ctrl+J — соединить два узла. У прямоугольника и многоугольника щелчок по вершине показывает кружок скругления этого угла."
    }

    fn on_event(&mut self, ev: &InputEvent, ctx: &ToolCtx<'_>) -> ToolOutput {
        match ev {
            InputEvent::Down(p) => self.on_down(p, ctx),
            InputEvent::Move { ev: p, pressed: true } => self.on_drag(p, ctx),
            InputEvent::Move { ev: p, pressed: false } => {
                self.update_hover(p, ctx);
                ToolOutput::default()
            }
            InputEvent::Up(p) => {
                self.update_hover(p, ctx);
                self.on_up()
            }
            InputEvent::Key(ToolKey::Delete | ToolKey::Backspace) => self.delete_selected(ctx),
            InputEvent::Key(ToolKey::Split) => self.split_selected(ctx),
            InputEvent::Key(ToolKey::Join) => self.join_selected(ctx),
            InputEvent::Key(ToolKey::Enter) => {
                self.selected.clear();
                ToolOutput::default()
            }
            InputEvent::Key(ToolKey::Escape) => {
                self.cancel();
                ToolOutput::select(Vec::new())
            }
        }
    }

    fn overlay(&self, ctx: &ToolCtx<'_>) -> Overlay {
        if let Some((id, prim)) = self.live(ctx) {
            let picked = Self::picked(ctx, id);
            let mut overlay = Overlay { outlines: vec![prim.to_bezpath()], ..Overlay::default() };
            overlay.handles.extend(
                prim.vertices()
                    .into_iter()
                    .enumerate()
                    .map(|(i, pos)| OverlayHandle::Node { pos, highlighted: picked == Some(i) }),
            );
            if let Some(i) = picked {
                overlay.handles.extend(corners::handles(prim, Corners::One(i), ctx));
            }
            return overlay;
        }
        let Some((_, geometry)) = self.target(ctx) else { return Overlay::default() };
        let mut overlay = Overlay { outlines: vec![geometry.to_bezpath()], ..Overlay::default() };
        match &geometry {
            Geometry::Bezier(path) => {
                for i in self.visible_handle_nodes(path) {
                    let node = &path.nodes[i];
                    for handle in [node.handle_in, node.handle_out] {
                        if handle != Vec2::ZERO {
                            overlay.handles.push(OverlayHandle::Handle { anchor: node.pos, pos: node.pos + handle });
                        }
                    }
                }
                overlay.handles.extend(
                    path.nodes
                        .iter()
                        .enumerate()
                        .map(|(i, n)| OverlayHandle::Node { pos: n.pos, highlighted: self.selected.contains(&i) }),
                );
            }
            Geometry::BSpline(spline) => {
                let mut polygon = BezPath::new();
                for (i, &p) in spline.ctrl.iter().enumerate() {
                    if i == 0 { polygon.move_to(p) } else { polygon.line_to(p) }
                }
                if spline.closed {
                    polygon.close_path();
                }
                overlay.guides.push(polygon);
                overlay.handles.extend(
                    spline
                        .ctrl
                        .iter()
                        .enumerate()
                        .map(|(i, &pos)| OverlayHandle::Control { pos, highlighted: self.selected.contains(&i) }),
                );
            }
            Geometry::Freehand { .. } | Geometry::Primitive(_) | Geometry::Compound(_) => {}
        }
        overlay
    }

    fn finish(&mut self, _ctx: &ToolCtx<'_>) -> ToolOutput {
        self.drag = None;
        self.corner_drag = None;
        ToolOutput::default()
    }

    fn cancel(&mut self) {
        self.drag = None;
        self.corner_drag = None;
        self.hover = None;
        self.selected.clear();
        self.target = None;
    }

    fn is_active(&self) -> bool {
        self.drag.is_some() || self.corner_drag.is_some()
    }

    fn wants_keys(&self) -> bool {
        true
    }

    fn cursor(&self) -> Option<ToolCursor> {
        if self.corner_drag.is_some() {
            return Some(ToolCursor::CornerHandle);
        }
        self.hover.filter(|_| self.drag.is_none()).map(QuickAction::cursor)
    }
}
