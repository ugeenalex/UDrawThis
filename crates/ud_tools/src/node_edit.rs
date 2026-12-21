use crate::corners::{self, CornerGrab, Corners};
use crate::hit::shape_at;
use crate::path_edit::{self, PathEditError};
use crate::quick_nodes::{self, QuickAction, QuickHit};
use crate::select::HIT_TOLERANCE_PX;
use crate::{
    InputEvent, Overlay, OverlayHandle, PointerEvent, SnapLine, Tool, ToolCtx, ToolCursor, ToolKey, ToolOutput,
    next_group,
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
    /// Рамка выбора узлов.
    marquee: Option<Marquee>,
    /// Линии привязки перетаскиваемого узла.
    snaps: Vec<SnapLine>,
}

/// Рамка выбора узлов протяжкой.
#[derive(Clone, Copy, Debug)]
struct Marquee {
    start: Point,
    end: Point,
    /// Shift: добавить к выбранным узлам.
    additive: bool,
    /// Нажали мимо фигур: щелчок без протяжки снимает выделение.
    on_empty: bool,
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
        if self.target != Some(id) {
            self.selected.clear();
        }
        self.target = Some(id);
        let editable = Geometry::Primitive(prim.clone()).to_editable();
        if let Geometry::Bezier(path) = &editable
            && let Some(node) = path.nodes.iter().rposition(|n| n.pos.distance(p.pos) <= radius)
        {
            // Как у контура: Shift добавляет вершину, выбранная тянется вместе с остальными.
            if !p.mods.shift && !self.selected.contains(&node) {
                self.selected.clear();
            }
            self.selected.retain(|&k| k != node);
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
            Geometry::Bezier(_) | Geometry::Compound(_) => {
                // Ручки видны у выбранного узла и соседей — их проверяем первыми.
                let handles = self.visible_handle_nodes(geometry);
                let handle = handles.iter().find_map(|&i| {
                    let n = node_at(geometry, i)?;
                    if n.handle_out != Vec2::ZERO && near(n.out_point()) {
                        Some(Grab::HandleOut(i))
                    } else if n.handle_in != Vec2::ZERO && near(n.in_point()) {
                        Some(Grab::HandleIn(i))
                    } else {
                        None
                    }
                });
                handle.or_else(|| all_nodes(geometry).iter().rposition(|n| near(n.pos)).map(Grab::Node))
            }
            Geometry::BSpline(spline) => spline.ctrl.iter().rposition(|&p| near(p)).map(Grab::Node),
            Geometry::Freehand { .. } | Geometry::Primitive(_) => None,
        }
    }

    /// Узлы с видимыми ручками: основной выбранный и его соседи по его контуру.
    fn visible_handle_nodes(&self, geometry: &Geometry) -> Vec<usize> {
        let Some(paths) = contours(geometry) else { return Vec::new() };
        let Some((c, i)) = self.primary().and_then(|i| locate(paths, i)) else { return Vec::new() };
        let (path, base) = (&paths[c], first_index(paths, c));
        let n = path.nodes.len();
        let mut out = vec![i];
        if i > 0 || path.closed {
            out.push((i + n - 1) % n);
        }
        if i + 1 < n || path.closed {
            out.push((i + 1) % n);
        }
        out.dedup();
        out.into_iter().map(|k| base + k).collect()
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
                // Shift добавляет узел к выбранным (для соединения двух узлов);
                // выбранный узел тянется вместе с остальными выбранными.
                if !p.mods.shift && !self.selected.contains(&i) {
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
        let hit = shape_at(ctx.doc, ctx.isolation, p.pos, ctx.screen_px(HIT_TOLERANCE_PX));
        let current = self.target_id(ctx);
        match hit {
            // Мимо фигур или по самой правленой фигуре — рамка выбора узлов.
            None => {}
            Some(hit) if Some(hit) == current => {}
            Some(hit) => {
                self.selected.clear();
                self.target = Some(hit);
                let mut out = ToolOutput::select(vec![hit]);
                if ctx.corner.is_some() {
                    out.corner = Some(None);
                }
                return out;
            }
        }
        if !p.mods.shift {
            self.selected.clear();
        }
        self.marquee = Some(Marquee { start: p.pos, end: p.pos, additive: p.mods.shift, on_empty: hit.is_none() });
        ToolOutput::default()
    }

    /// Отпускание рамки: узлы внутри неё выбраны; щелчок мимо фигур снимает выделение.
    fn finish_marquee(&mut self, m: Marquee, ctx: &ToolCtx<'_>) -> ToolOutput {
        let rect = kurbo::Rect::from_points(m.start, m.end);
        let tiny = m.start.distance(m.end) < ctx.screen_px(DRAG_THRESHOLD_PX);
        if tiny {
            if m.additive {
                return ToolOutput::default();
            }
            // Щелчок по самой фигуре мимо узлов снимает выбор узлов и угла, мимо фигур — и выделение.
            let mut out = ToolOutput::default();
            if m.on_empty {
                self.target = None;
                out.select = Some(Vec::new());
            }
            self.selected.clear();
            if ctx.corner.is_some() {
                out.corner = Some(None);
            }
            return out;
        }
        let mut out = ToolOutput::default();
        // Без правленой фигуры рамка берёт верхнюю фигуру, задетую ею.
        let id = match self.target_id(ctx) {
            Some(id) => id,
            None => {
                let Some(&id) = crate::hit::shapes_in_rect(ctx.doc, ctx.isolation, rect).last() else { return out };
                self.target = Some(id);
                out.select = Some(vec![id]);
                id
            }
        };
        self.target = Some(id);
        let Some((geometry, _)) = ctx.doc.shape(id) else { return out };
        let editable = geometry.to_editable();
        let points: Vec<Point> = match &editable {
            Geometry::BSpline(spline) => spline.ctrl.clone(),
            other => all_nodes(other).iter().map(|n| n.pos).collect(),
        };
        for (i, p) in points.into_iter().enumerate() {
            if rect.contains(p) && !self.selected.contains(&i) {
                self.selected.push(i);
            }
        }
        out
    }

    /// Выбран ли узел контура в этой точке (вершина живого примитива).
    fn selected_at(&self, ctx: &ToolCtx<'_>, pos: Point) -> bool {
        let Some((_, geometry)) = self.target(ctx) else { return false };
        self.selected.iter().any(|&i| node_at(&geometry, i).is_some_and(|n| n.pos.distance(pos) < 1e-6))
    }

    /// Узлы для сдвига: все выбранные, если среди них захваченный.
    fn moving_nodes(&self, grab: Grab) -> Vec<usize> {
        match grab {
            Grab::Node(i) if self.selected.contains(&i) => self.selected.clone(),
            Grab::Node(i) => vec![i],
            Grab::HandleIn(_) | Grab::HandleOut(_) => Vec::new(),
        }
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
        if let Some(m) = &mut self.marquee {
            m.end = p.pos;
            return ToolOutput::default();
        }
        let nodes = self.drag.as_ref().map(|d| self.moving_nodes(d.grab)).unwrap_or_default();
        let (Some(drag), Some(id)) = (&mut self.drag, self.target) else { return ToolOutput::default() };
        let mut delta = p.pos - drag.start;
        if !drag.moved && delta.hypot() < ctx.screen_px(DRAG_THRESHOLD_PX) {
            return ToolOutput::default();
        }
        drag.moved = true;
        // Захваченная точка притягивается к узлам и краям других объектов, к направляющим.
        self.snaps.clear();
        if let (Some(snapper), Some(from)) = (ctx.snapper(p.mods), grab_point(&drag.origin, drag.grab)) {
            let (to, lines) = snapper.snap_point(from + delta);
            delta = to - from;
            self.snaps = lines;
        }
        let geometry = moved(drag.origin.clone(), drag.grab, &nodes, delta, p.mods.alt);
        ToolOutput::command(SetGeometry::new(id, geometry)).grouped(drag.group)
    }

    fn on_up(&mut self, ctx: &ToolCtx<'_>) -> ToolOutput {
        self.snaps.clear();
        if let Some(m) = self.marquee.take() {
            return self.finish_marquee(m, ctx);
        }
        if self.corner_drag.take().is_some() {
            return ToolOutput::default();
        }
        let Some(drag) = self.drag.take() else { return ToolOutput::default() };
        match (drag.moved, drag.toggle_on_click, drag.grab, self.target) {
            (false, true, Grab::Node(i), Some(id)) => {
                let mut geometry = drag.origin;
                let Some(paths) = contours_mut(&mut geometry) else { return ToolOutput::default() };
                let Some((c, k)) = locate(paths, i) else { return ToolOutput::default() };
                toggle_node_type(&mut paths[c], k);
                ToolOutput::command(SetGeometry::new(id, geometry))
            }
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

/// Контуры Безье для правки: у `Bezier` — один, у составного (после Pathfinder) — все.
/// Узлы нумеруются подряд по контурам, поэтому выбор, рамка и сдвиг работают одинаково.
fn contours(geometry: &Geometry) -> Option<&[BezierPath]> {
    match geometry {
        Geometry::Bezier(path) => Some(std::slice::from_ref(path)),
        Geometry::Compound(paths) => Some(paths),
        _ => None,
    }
}

fn contours_mut(geometry: &mut Geometry) -> Option<&mut [BezierPath]> {
    match geometry {
        Geometry::Bezier(path) => Some(std::slice::from_mut(path)),
        Geometry::Compound(paths) => Some(paths),
        _ => None,
    }
}

/// Сквозной номер узла → (контур, узел в нём).
fn locate(paths: &[BezierPath], mut i: usize) -> Option<(usize, usize)> {
    for (c, path) in paths.iter().enumerate() {
        if i < path.nodes.len() {
            return Some((c, i));
        }
        i -= path.nodes.len();
    }
    None
}

/// Первый сквозной номер узлов контура `c`.
fn first_index(paths: &[BezierPath], c: usize) -> usize {
    paths[..c].iter().map(|p| p.nodes.len()).sum()
}

fn node_at(geometry: &Geometry, i: usize) -> Option<&BezierNode> {
    let paths = contours(geometry)?;
    let (c, k) = locate(paths, i)?;
    paths[c].nodes.get(k)
}

fn node_at_mut(geometry: &mut Geometry, i: usize) -> Option<&mut BezierNode> {
    let paths = contours_mut(geometry)?;
    let (c, k) = locate(paths, i)?;
    paths[c].nodes.get_mut(k)
}

/// Все узлы контуров подряд.
fn all_nodes(geometry: &Geometry) -> Vec<&BezierNode> {
    contours(geometry).map(|paths| paths.iter().flat_map(|p| &p.nodes).collect()).unwrap_or_default()
}

/// Положение захваченного узла или ручки.
fn grab_point(geometry: &Geometry, grab: Grab) -> Option<Point> {
    match (geometry, grab) {
        (Geometry::BSpline(spline), Grab::Node(i)) => spline.ctrl.get(i).copied(),
        (_, Grab::Node(i)) => node_at(geometry, i).map(|n| n.pos),
        (_, Grab::HandleOut(i)) => node_at(geometry, i).map(BezierNode::out_point),
        (_, Grab::HandleIn(i)) => node_at(geometry, i).map(BezierNode::in_point),
    }
}

/// Сдвигает узлы `nodes` на `delta` (ручки едут вместе с узлами).
fn move_nodes(geometry: Geometry, nodes: &[usize], delta: Vec2) -> Geometry {
    match geometry {
        mut g @ (Geometry::Bezier(_) | Geometry::Compound(_)) => {
            for &i in nodes {
                if let Some(n) = node_at_mut(&mut g, i) {
                    n.pos += delta;
                }
            }
            g
        }
        Geometry::BSpline(mut spline) => {
            for &i in nodes {
                if let Some(p) = spline.ctrl.get_mut(i) {
                    *p += delta;
                }
            }
            Geometry::BSpline(spline)
        }
        other => other,
    }
}

/// Новая геометрия после сдвига захваченного элемента на `delta`: узел тянет
/// за собой все `nodes`, ручка двигается одна.
fn moved(geometry: Geometry, grab: Grab, nodes: &[usize], delta: Vec2, alt: bool) -> Geometry {
    match (geometry, grab) {
        (mut g, Grab::HandleOut(i) | Grab::HandleIn(i)) => {
            if let Some(node) = node_at_mut(&mut g, i) {
                move_handle(node, matches!(grab, Grab::HandleOut(_)), delta, alt);
            }
            g
        }
        (geometry, Grab::Node(_)) => move_nodes(geometry, nodes, delta),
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
        "Тяните узлы и ручки (Alt — излом, Ctrl — без привязки). Рамкой по пустому месту — выбрать несколько узлов, они тянутся вместе; стрелки — сдвиг на 1 px (Shift — на 10). Alt+клик по контуру — новый узел, Alt+клик по узлу — удалить его, Ctrl+клик — угол/гладкий, Shift+клик — ещё узел, Delete — удалить выбранные, C — разрезать в узле, Ctrl+J — соединить два узла. У прямоугольника и многоугольника щелчок по вершине показывает кружок скругления этого угла."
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
                self.on_up(ctx)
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
            overlay.handles.extend(prim.vertices().into_iter().enumerate().map(|(i, pos)| OverlayHandle::Node {
                pos,
                highlighted: picked == Some(i) || self.selected_at(ctx, pos),
            }));
            if let Some(i) = picked {
                overlay.handles.extend(corners::handles(prim, Corners::One(i), ctx));
            }
            overlay.marquee = self.marquee.map(|m| kurbo::Rect::from_points(m.start, m.end));
            return overlay;
        }
        let marquee = self.marquee.map(|m| kurbo::Rect::from_points(m.start, m.end));
        let snaps = if self.drag.is_some() { self.snaps.clone() } else { Vec::new() };
        let Some((_, geometry)) = self.target(ctx) else { return Overlay { marquee, ..Overlay::default() } };
        let mut overlay = Overlay { outlines: vec![geometry.to_bezpath()], marquee, snaps, ..Overlay::default() };
        match &geometry {
            Geometry::Bezier(_) | Geometry::Compound(_) => {
                for i in self.visible_handle_nodes(&geometry) {
                    let Some(node) = node_at(&geometry, i) else { continue };
                    for handle in [node.handle_in, node.handle_out] {
                        if handle != Vec2::ZERO {
                            overlay.handles.push(OverlayHandle::Handle { anchor: node.pos, pos: node.pos + handle });
                        }
                    }
                }
                overlay.handles.extend(
                    all_nodes(&geometry)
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
            Geometry::Freehand { .. } | Geometry::Primitive(_) => {}
        }
        overlay
    }

    fn finish(&mut self, _ctx: &ToolCtx<'_>) -> ToolOutput {
        self.drag = None;
        self.corner_drag = None;
        self.marquee = None;
        self.snaps.clear();
        ToolOutput::default()
    }

    fn cancel(&mut self) {
        self.drag = None;
        self.corner_drag = None;
        self.marquee = None;
        self.snaps.clear();
        self.hover = None;
        self.selected.clear();
        self.target = None;
    }

    fn is_active(&self) -> bool {
        self.drag.is_some() || self.corner_drag.is_some() || self.marquee.is_some()
    }

    fn nudge(&mut self, delta: Vec2, ctx: &ToolCtx<'_>) -> Option<ToolOutput> {
        if self.selected.is_empty() {
            return None;
        }
        let (id, geometry) = self.target(ctx)?;
        Some(ToolOutput::command(SetGeometry::new(id, move_nodes(geometry, &self.selected, delta))))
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
