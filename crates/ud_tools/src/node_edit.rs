use crate::hit::{distance_sq_to_path, shape_at};
use crate::path_edit::{self, PathEditError, min_nodes};
use crate::select::HIT_TOLERANCE_PX;
use crate::{InputEvent, Overlay, OverlayHandle, PointerEvent, Tool, ToolCtx, ToolKey, ToolOutput, next_group};
use kurbo::{BezPath, CubicBez, ParamCurve, ParamCurveNearest, Point, Vec2};
use ud_model::command::SetGeometry;
use ud_model::{BSpline, BezierNode, BezierPath, Geometry, GroupKey, NodeId, NodeType};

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
}

impl NodeTool {
    /// Редактируемая фигура: последняя выбранная этим инструментом или первая из выделения.
    fn target(&self, ctx: &ToolCtx<'_>) -> Option<(NodeId, Geometry)> {
        let id = self.target.filter(|id| ctx.selection.contains(id)).or_else(|| ctx.selection.first().copied())?;
        if !ctx.doc.is_editable(id) {
            return None;
        }
        Some((id, ctx.doc.shape(id)?.0.to_editable()))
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
        let radius = ctx.screen_px(GRAB_RADIUS_PX);
        if let Some((id, geometry)) = self.target(ctx) {
            if let Some(grab) = self.grab_at(&geometry, p.pos, radius) {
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
                    toggle_on_click: p.mods.alt && matches!(grab, Grab::Node(_)),
                });
                return ToolOutput::default();
            }
            if p.mods.ctrl && on_outline(&geometry, p.pos, ctx.screen_px(HIT_TOLERANCE_PX)) {
                let (geometry, index) = insert_node(geometry, p.pos);
                self.selected = vec![index];
                return ToolOutput::command(SetGeometry::new(id, geometry));
            }
        }
        self.selected.clear();
        match shape_at(ctx.doc, p.pos, ctx.screen_px(HIT_TOLERANCE_PX)) {
            Some(hit) => {
                self.target = Some(hit);
                ToolOutput::select(vec![hit])
            }
            None => {
                self.target = None;
                ToolOutput::select(Vec::new())
            }
        }
    }

    fn on_drag(&mut self, p: &PointerEvent, ctx: &ToolCtx<'_>) -> ToolOutput {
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
        let mut doomed = self.selected.clone();
        doomed.sort_unstable();
        doomed.dedup();
        let remove = |items: usize, closed: bool| {
            doomed.last().is_some_and(|&i| i < items) && items - doomed.len() >= min_nodes(closed)
        };
        let geometry = match geometry {
            Geometry::Bezier(mut path) if remove(path.nodes.len(), path.closed) => {
                for &i in doomed.iter().rev() {
                    path.nodes.remove(i);
                }
                Geometry::Bezier(path)
            }
            Geometry::BSpline(mut spline) if remove(spline.ctrl.len(), spline.closed) => {
                for &i in doomed.iter().rev() {
                    spline.ctrl.remove(i);
                }
                Geometry::BSpline(spline)
            }
            _ => return ToolOutput::status(PathEditError::TooFewNodes.message()),
        };
        self.selected.clear();
        ToolOutput::command(SetGeometry::new(id, geometry))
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

fn on_outline(geometry: &Geometry, pos: Point, tol: f64) -> bool {
    distance_sq_to_path(&geometry.to_bezpath(), pos) <= tol * tol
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

/// Вставка узла в ближайшую к `pos` точку контура без изменения формы.
/// Возвращает геометрию и индекс нового узла.
fn insert_node(geometry: Geometry, pos: Point) -> (Geometry, usize) {
    match geometry {
        Geometry::Bezier(mut path) => {
            let n = path.nodes.len();
            let segments = if path.closed { n } else { n - 1 };
            let segment = |k: usize| {
                let (a, b) = (path.nodes[k], path.nodes[(k + 1) % n]);
                CubicBez::new(a.pos, a.out_point(), b.in_point(), b.pos)
            };
            let Some((k, t)) = (0..segments)
                .map(|k| {
                    let near = segment(k).nearest(pos, 1e-4);
                    (k, near.t, near.distance_sq)
                })
                .min_by(|a, b| a.2.total_cmp(&b.2))
                .map(|(k, t, _)| (k, t))
            else {
                return (Geometry::Bezier(path), 0);
            };
            let (a, b) = (path.nodes[k], path.nodes[(k + 1) % n]);
            let node = if a.handle_out == Vec2::ZERO && b.handle_in == Vec2::ZERO {
                BezierNode::corner(a.pos.lerp(b.pos, t))
            } else {
                let cubic = segment(k);
                let (left, right) = (cubic.subsegment(0.0..t), cubic.subsegment(t..1.0));
                path.nodes[k].handle_out = left.p1 - left.p0;
                path.nodes[(k + 1) % n].handle_in = right.p2 - right.p3;
                BezierNode {
                    pos: left.p3,
                    handle_in: left.p2 - left.p3,
                    handle_out: right.p1 - right.p0,
                    kind: NodeType::Smooth,
                }
            };
            path.nodes.insert(k + 1, node);
            (Geometry::Bezier(path), k + 1)
        }
        Geometry::BSpline(mut spline) => {
            let index = bspline_insert_index(&spline, pos);
            spline.ctrl.insert(index, pos);
            (Geometry::BSpline(spline), index)
        }
        other => (other, 0),
    }
}

/// Куда вставить контрольную точку: между соседями, обход через которых удлиняется меньше всего.
fn bspline_insert_index(spline: &BSpline, pos: Point) -> usize {
    let n = spline.ctrl.len();
    let pairs = if spline.closed { n } else { n.saturating_sub(1) };
    (0..pairs)
        .min_by(|&i, &j| {
            let cost = |k: usize| {
                let (a, b) = (spline.ctrl[k], spline.ctrl[(k + 1) % n]);
                a.distance(pos) + pos.distance(b) - a.distance(b)
            };
            cost(i).total_cmp(&cost(j))
        })
        .map_or(n, |k| k + 1)
}

impl Tool for NodeTool {
    fn name(&self) -> &'static str {
        "Узлы"
    }

    fn hint(&self) -> &'static str {
        "Тяните узлы и ручки (Alt — излом). Alt+клик — угол/гладкий, Shift+клик — ещё узел, Ctrl+клик по контуру — новый узел, Delete — удалить, C — разрезать в узле, Ctrl+J — соединить два узла."
    }

    fn on_event(&mut self, ev: &InputEvent, ctx: &ToolCtx<'_>) -> ToolOutput {
        match ev {
            InputEvent::Down(p) => self.on_down(p, ctx),
            InputEvent::Move { ev: p, pressed: true } => self.on_drag(p, ctx),
            InputEvent::Move { .. } => ToolOutput::default(),
            InputEvent::Up(_) => self.on_up(),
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
        ToolOutput::default()
    }

    fn cancel(&mut self) {
        self.drag = None;
        self.selected.clear();
        self.target = None;
    }

    fn is_active(&self) -> bool {
        self.drag.is_some()
    }

    fn wants_keys(&self) -> bool {
        true
    }
}
