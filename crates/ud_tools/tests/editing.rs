//! Инструменты правки: выбор, узлы, заливка, B-сплайн.

use kurbo::{Point, Rect, Shape, Vec2};
use ud_model::command::{AddNode, ReparentNode};
use ud_model::{
    BezierNode, BezierPath, Document, Geometry, History, Node, NodeId, NodeType, Paint, Primitive, Rgba, Style,
};
use ud_tools::{
    BSplineTool, FillTool, InputEvent, Modifiers, NodeTool, PencilTool, PointerEvent, QuickNodes, SelectTool,
    ShapeParams, Snapper, Tool, ToolCtx, ToolCursor, ToolKey,
};

/// Документ, история и выделение — как их держит приложение.
struct Harness {
    doc: Document,
    history: History,
    selection: Vec<NodeId>,
    style: Style,
    /// Группа, в которую вошли двойным щелчком.
    isolation: Option<NodeId>,
    /// Сколько раз инструмент попросил продублировать выделение (Alt+перетаскивание).
    duplicated: usize,
    /// Выделенный угол для скругления.
    corner: Option<(NodeId, usize)>,
    /// Привязка, как её собирает приложение.
    snap: Option<Snapper>,
}

impl Harness {
    fn new() -> Self {
        Self {
            doc: Document::default(),
            history: History::default(),
            selection: Vec::new(),
            style: Style::default(),
            isolation: None,
            duplicated: 0,
            corner: None,
            snap: None,
        }
    }

    /// Привязка к холсту и объектам вне выделения.
    fn enable_snap(&mut self) {
        let mut snapper = Snapper::new(1.0);
        snapper.add_canvas(&self.doc.canvas);
        snapper.add_objects(&self.doc, None, &self.selection);
        self.snap = Some(snapper);
    }

    /// Группа из фигур, как делает Ctrl+G.
    fn group(&mut self, ids: &[NodeId]) -> NodeId {
        let layer = self.doc.layers()[0];
        let cmd = AddNode::new("", Node::group("g"), Some(layer), None);
        self.history.execute(&mut self.doc, Box::new(cmd)).unwrap();
        let group = *self.doc.children_of(Some(layer)).last().unwrap();
        for (i, &id) in ids.iter().enumerate() {
            self.history.execute(&mut self.doc, Box::new(ReparentNode::new("", id, Some(group), i))).unwrap();
        }
        group
    }

    fn add(&mut self, geometry: Geometry, style: Style) -> NodeId {
        let layer = self.doc.layers()[0];
        let cmd = AddNode::new("", Node::shape("f", geometry, style), Some(layer), None);
        self.history.execute(&mut self.doc, Box::new(cmd)).unwrap();
        *self.doc.children_of(Some(layer)).last().unwrap()
    }

    fn send(&mut self, tool: &mut dyn Tool, ev: InputEvent) {
        let ctx = ToolCtx {
            doc: &self.doc,
            layer: self.doc.layers().first().copied(),
            style: self.style.clone(),
            zoom: 1.0,
            smoothing: 0.5,
            selection: &self.selection,
            isolation: self.isolation,
            merged: false,
            keep_proportions: false,
            shape: ShapeParams::default(),
            corner: self.corner,
            snap: self.snap.as_ref(),
        };
        let out = match ev {
            NUDGE => tool.nudge(Vec2::new(1.0, 0.0), &ctx).unwrap_or_default(),
            _ => tool.on_event(&ev, &ctx),
        };
        if out.duplicate.is_some() {
            self.duplicated += 1;
        }
        self.history.execute_all(&mut self.doc, out.commands, out.group).unwrap();
        if let Some(sel) = out.select {
            self.selection = sel;
        }
        if let Some(corner) = out.corner {
            self.corner = corner;
        }
        if matches!(ev, InputEvent::Up(_)) {
            self.history.seal();
        }
    }

    fn drag(&mut self, tool: &mut dyn Tool, from: Point, to: Point, mods: Modifiers) {
        self.send(tool, InputEvent::Down(at(from, mods)));
        for i in 1..=4 {
            let p = from.lerp(to, f64::from(i) / 4.0);
            self.send(tool, InputEvent::Move { ev: at(p, mods), pressed: true });
        }
        self.send(tool, InputEvent::Up(at(to, mods)));
    }

    fn click(&mut self, tool: &mut dyn Tool, pos: Point, mods: Modifiers) {
        self.send(tool, InputEvent::Down(at(pos, mods)));
        self.send(tool, InputEvent::Up(at(pos, mods)));
    }

    fn geometry(&self, id: NodeId) -> Geometry {
        self.doc.shape(id).unwrap().0.clone()
    }
}

fn at(pos: Point, mods: Modifiers) -> PointerEvent {
    PointerEvent { pos, pressure: 1.0, time: 0.0, mods }
}

/// Условное событие «стрелка вправо» для `Harness::send`.
const NUDGE: InputEvent = InputEvent::Key(ToolKey::Join);

const NONE: Modifiers = Modifiers { shift: false, alt: false, ctrl: false };

fn filled() -> Style {
    Style { fill: Some(Paint::Solid(Rgba::BLACK)), ..Style::default() }
}

fn rect(x: f64, y: f64) -> Geometry {
    Geometry::Primitive(Primitive::rect(Rect::new(x, y, x + 20.0, y + 20.0)))
}

#[test]
fn select_click_drag_moves_and_undoes_in_one_step() {
    let mut h = Harness::new();
    let a = h.add(rect(0.0, 0.0), filled());
    let mut tool = SelectTool::default();
    h.drag(&mut tool, Point::new(10.0, 10.0), Point::new(40.0, 50.0), NONE);
    assert_eq!(h.selection, vec![a]);
    assert_eq!(h.geometry(a), rect(30.0, 40.0));
    h.history.undo(&mut h.doc).unwrap();
    assert_eq!(h.geometry(a), rect(0.0, 0.0));
}

#[test]
fn select_marquee_and_shift_toggle() {
    let mut h = Harness::new();
    let a = h.add(rect(0.0, 0.0), filled());
    let b = h.add(rect(100.0, 0.0), filled());
    let mut tool = SelectTool::default();
    h.drag(&mut tool, Point::new(-5.0, -5.0), Point::new(200.0, 30.0), NONE);
    assert_eq!(h.selection, vec![a, b]);
    h.click(&mut tool, Point::new(110.0, 10.0), Modifiers { shift: true, ..NONE });
    assert_eq!(h.selection, vec![a]);
    h.click(&mut tool, Point::new(500.0, 500.0), NONE);
    h.send(&mut tool, InputEvent::Key(ToolKey::Escape));
    assert!(h.selection.is_empty());
}

#[test]
fn group_is_selected_and_moved_as_one() {
    let mut h = Harness::new();
    let a = h.add(rect(0.0, 0.0), filled());
    let b = h.add(rect(100.0, 0.0), filled());
    let g = h.group(&[a, b]);
    let mut tool = SelectTool::default();
    h.drag(&mut tool, Point::new(10.0, 10.0), Point::new(20.0, 30.0), NONE);
    assert_eq!(h.selection, vec![g]);
    assert_eq!(h.geometry(a), rect(10.0, 20.0));
    assert_eq!(h.geometry(b), rect(110.0, 20.0));
    // Рамка и ручки — по обеим фигурам группы.
    let ctx = ToolCtx {
        doc: &h.doc,
        layer: None,
        style: Style::default(),
        zoom: 1.0,
        smoothing: 0.0,
        selection: &h.selection,
        isolation: None,
        merged: false,
        keep_proportions: false,
        shape: ShapeParams::default(),
        corner: None,
        snap: None,
    };
    let overlay = tool.overlay(&ctx);
    assert_eq!(overlay.outlines.len(), 2);
    let corners = [(10.0, 20.0), (130.0, 20.0), (130.0, 40.0), (10.0, 40.0)].map(Point::from);
    assert_eq!(overlay.boxes, vec![corners]);

    // Внутри группы выбирается отдельная фигура, а то, что вне группы, недоступно.
    let c = h.add(rect(0.0, 100.0), filled());
    h.isolation = Some(g);
    h.click(&mut tool, Point::new(115.0, 25.0), NONE);
    assert_eq!(h.selection, vec![b]);
    h.click(&mut tool, Point::new(5.0, 105.0), NONE);
    assert!(h.selection.is_empty());
    assert!(h.doc.node(c).is_some());
}

#[test]
fn alt_drag_asks_for_a_copy_once() {
    let mut h = Harness::new();
    let a = h.add(rect(0.0, 0.0), filled());
    let mut tool = SelectTool::default();
    h.drag(&mut tool, Point::new(10.0, 10.0), Point::new(50.0, 10.0), Modifiers { alt: true, ..NONE });
    assert_eq!(h.duplicated, 1);
    // В тесте копию никто не создал: двигается сам объект, без потери первого шага.
    assert_eq!(h.geometry(a), rect(40.0, 0.0));
}

#[test]
fn select_delete_removes_selection() {
    let mut h = Harness::new();
    let a = h.add(rect(0.0, 0.0), filled());
    let mut tool = SelectTool::default();
    h.click(&mut tool, Point::new(5.0, 5.0), NONE);
    h.send(&mut tool, InputEvent::Key(ToolKey::Delete));
    assert!(h.doc.node(a).is_none());
    assert!(h.selection.is_empty());
}

#[test]
fn stroke_only_shape_is_hit_near_outline_only() {
    let mut h = Harness::new();
    let a = h.add(rect(0.0, 0.0), Style::default());
    let mut tool = SelectTool::default();
    h.click(&mut tool, Point::new(10.0, 10.0), NONE);
    assert!(h.selection.is_empty(), "внутри незалитой фигуры пусто");
    h.click(&mut tool, Point::new(10.0, 1.0), NONE);
    assert_eq!(h.selection, vec![a]);
}

fn line_path() -> Geometry {
    Geometry::Bezier(BezierPath {
        nodes: vec![BezierNode::corner(Point::new(0.0, 0.0)), BezierNode::corner(Point::new(100.0, 0.0))],
        closed: false,
    })
}

#[test]
fn node_tool_drags_node_and_converts_primitive() {
    let mut h = Harness::new();
    let a = h.add(rect(0.0, 0.0), filled());
    h.selection = vec![a];
    let mut tool = NodeTool::default();
    h.drag(&mut tool, Point::new(20.0, 20.0), Point::new(30.0, 25.0), NONE);
    let Geometry::Bezier(path) = h.geometry(a) else { panic!("примитив стал контуром") };
    assert!(path.nodes.iter().any(|n| n.pos == Point::new(30.0, 25.0)));
    h.history.undo(&mut h.doc).unwrap();
    assert_eq!(h.geometry(a), rect(0.0, 0.0), "одна отмена возвращает примитив");
}

#[test]
fn node_tool_inserts_deletes_and_toggles() {
    let mut h = Harness::new();
    let a = h.add(line_path(), Style::default());
    h.selection = vec![a];
    let mut tool = NodeTool::default();
    let alt = Modifiers { alt: true, ..NONE };
    let ctrl = Modifiers { ctrl: true, ..NONE };
    let nodes = |h: &Harness| match h.geometry(a) {
        Geometry::Bezier(path) => path.nodes,
        other => panic!("ожидался контур Безье, а не {other:?}"),
    };

    // Ctrl по контуру больше не добавляет точку.
    h.click(&mut tool, Point::new(50.0, 0.5), ctrl);
    assert_eq!(nodes(&h).len(), 2);

    h.send(&mut tool, InputEvent::Move { ev: at(Point::new(50.0, 0.5), alt), pressed: false });
    assert_eq!(tool.cursor(), Some(ToolCursor::AddNode), "над контуром с Alt — «+»");
    h.send(&mut tool, InputEvent::Move { ev: at(Point::new(50.0, 0.5), NONE), pressed: false });
    assert_eq!(tool.cursor(), None, "без Alt — обычный значок инструмента");

    h.click(&mut tool, Point::new(50.0, 0.5), alt);
    let path = nodes(&h);
    assert_eq!(path.len(), 3);
    assert!((path[1].pos - Point::new(50.0, 0.0)).hypot() < 0.1);
    assert_eq!(tool.cursor(), Some(ToolCursor::RemoveNode), "после добавления курсор над новым узлом — «−»");

    h.click(&mut tool, Point::new(50.0, 0.0), ctrl);
    let path = nodes(&h);
    assert_eq!(path[1].kind, NodeType::Smooth, "Ctrl+клик по узлу — угол/гладкий");
    assert!(path[1].handle_out.x > 0.0);

    h.click(&mut tool, Point::new(50.0, 0.0), alt);
    assert_eq!(nodes(&h).len(), 2, "Alt+клик по узлу удаляет его");

    h.click(&mut tool, Point::new(30.0, 0.0), alt);
    h.click(&mut tool, Point::new(30.0, 0.0), NONE);
    h.send(&mut tool, InputEvent::Key(ToolKey::Delete));
    assert_eq!(nodes(&h).len(), 2, "Delete удаляет выбранный узел");
}

#[test]
fn smooth_handle_drag_keeps_opposite_collinear() {
    let mut h = Harness::new();
    let node = BezierNode::smooth(Point::new(50.0, 0.0), Vec2::new(10.0, 0.0));
    let geom = Geometry::Bezier(BezierPath {
        nodes: vec![BezierNode::corner(Point::ZERO), node, BezierNode::corner(Point::new(100.0, 0.0))],
        closed: false,
    });
    let a = h.add(geom, Style::default());
    h.selection = vec![a];
    let mut tool = NodeTool::default();
    h.click(&mut tool, Point::new(50.0, 0.0), NONE);
    h.drag(&mut tool, Point::new(60.0, 0.0), Point::new(50.0, 10.0), NONE);
    let Geometry::Bezier(path) = h.geometry(a) else { panic!() };
    let n = path.nodes[1];
    assert!((n.handle_out - Vec2::new(0.0, 10.0)).hypot() < 1e-9);
    assert!((n.handle_in - Vec2::new(0.0, -10.0)).hypot() < 1e-9);
}

#[test]
fn fill_tool_sets_fill_of_clicked_shape() {
    let mut h = Harness::new();
    let a = h.add(rect(0.0, 0.0), Style::default());
    let red = Paint::Solid(Rgba::new(1.0, 0.0, 0.0, 1.0));
    h.style.fill = Some(red.clone());
    let mut tool = FillTool;
    h.click(&mut tool, Point::new(10.0, 0.5), NONE);
    assert_eq!(h.doc.shape(a).unwrap().1.fill, Some(red));
    h.click(&mut tool, Point::new(10.0, 10.0), Modifiers { alt: true, ..NONE });
    assert_eq!(h.doc.shape(a).unwrap().1.fill, None);
}

#[test]
fn fill_tool_fills_open_path_by_clicking_inside() {
    let mut h = Harness::new();
    let open = Geometry::Bezier(BezierPath {
        nodes: vec![
            BezierNode::corner(Point::new(0.0, 0.0)),
            BezierNode::corner(Point::new(100.0, 0.0)),
            BezierNode::corner(Point::new(100.0, 100.0)),
        ],
        closed: false,
    });
    let a = h.add(open, Style::default());
    let red = Paint::Solid(Rgba::new(1.0, 0.0, 0.0, 1.0));
    h.style.fill = Some(red.clone());
    h.click(&mut FillTool, Point::new(80.0, 30.0), NONE);
    assert_eq!(h.doc.shape(a).unwrap().1.fill, Some(red), "клик внутри незамкнутого контура");
}

#[test]
fn bspline_tool_builds_closed_spline() {
    let mut h = Harness::new();
    let mut tool = BSplineTool::default();
    for p in [Point::new(0.0, 0.0), Point::new(50.0, 0.0), Point::new(25.0, 40.0), Point::new(0.5, 0.5)] {
        h.click(&mut tool, p, NONE);
    }
    let layer = h.doc.layers()[0];
    let id = h.doc.children_of(Some(layer))[0];
    let Geometry::BSpline(spline) = h.geometry(id) else { panic!() };
    assert!(spline.closed);
    assert_eq!(spline.ctrl.len(), 3);
}

#[test]
fn select_handles_scale_and_rotate_in_one_undo_step() {
    let mut h = Harness::new();
    let a = h.add(rect(0.0, 0.0), filled());
    h.selection = vec![a];
    let mut tool = SelectTool::default();

    // Правый нижний угол (20, 20) тянем в (40, 30): левый верхний остаётся на месте.
    h.drag(&mut tool, Point::new(20.0, 20.0), Point::new(40.0, 30.0), NONE);
    let Geometry::Primitive(Primitive::Rect { rect: r, .. }) = h.geometry(a) else {
        panic!("прямоугольник остаётся примитивом")
    };
    assert!((r.x0, r.y0, r.x1, r.y1) == (0.0, 0.0, 40.0, 30.0), "{r:?}");
    h.history.undo(&mut h.doc).unwrap();
    assert_eq!(h.geometry(a), rect(0.0, 0.0), "весь жест — один шаг отмены");

    // За правым верхним углом — поворот: фигура становится контуром, центр на месте.
    h.drag(&mut tool, Point::new(30.0, -10.0), Point::new(30.0, 30.0), NONE);
    let rotated = h.geometry(a);
    assert!(matches!(rotated, Geometry::Bezier(_)));
    let c = rotated.to_bezpath().bounding_box().center();
    assert!((c - Point::new(10.0, 10.0)).hypot() < 1e-6, "{c:?}");
}

#[test]
fn alt_over_outline_adds_and_alt_over_node_removes_with_any_drawing_tool() {
    let mut h = Harness::new();
    let a = h.add(rect(0.0, 0.0), filled());
    let alt = Modifiers { alt: true, ..NONE };
    let mut tool = QuickNodes::new(PencilTool::default());
    let nodes = |h: &Harness| match h.geometry(a) {
        Geometry::Bezier(path) => path.nodes.len(),
        other => panic!("ожидался контур Безье, а не {other:?}"),
    };
    h.send(&mut tool, InputEvent::Move { ev: at(Point::new(10.0, 0.0), alt), pressed: false });
    assert_eq!(tool.cursor(), Some(ToolCursor::AddNode));
    h.click(&mut tool, Point::new(10.0, 0.0), alt);
    assert_eq!(nodes(&h), 5, "точка добавлена на верхнюю сторону");
    assert_eq!(h.selection, vec![a]);
    assert_eq!(h.doc.children_of(h.doc.layers().first().copied()).len(), 1, "карандаш ничего не нарисовал");

    h.click(&mut tool, Point::new(10.0, 0.0), alt);
    assert_eq!(nodes(&h), 4, "Alt по узлу удаляет его");
    // Без Alt инструмент рисует как обычно.
    h.drag(&mut tool, Point::new(50.0, 50.0), Point::new(90.0, 60.0), NONE);
    assert_eq!(h.doc.children_of(h.doc.layers().first().copied()).len(), 2);
}

/// Точка скругления угла `i` при масштабе 1 (отступ 14 px).
fn corner_widget(h: &Harness, id: NodeId, i: usize) -> Point {
    let Geometry::Primitive(prim) = h.geometry(id) else { panic!("не примитив") };
    let c = prim.corners()[i];
    c.vertex + c.bisector * (14.0 + c.effective / c.sin_half)
}

fn primitive(h: &Harness, id: NodeId) -> Primitive {
    let Geometry::Primitive(prim) = h.geometry(id) else { panic!("не примитив") };
    prim
}

#[test]
fn select_tool_corner_widget_rounds_all_corners() {
    let mut h = Harness::new();
    let a = h.add(Geometry::Primitive(Primitive::rect(Rect::new(0.0, 0.0, 200.0, 100.0))), filled());
    let mut tool = SelectTool::default();
    h.click(&mut tool, Point::new(100.0, 50.0), NONE);
    assert_eq!(h.selection, vec![a]);

    // Протяжка вдоль биссектрисы на 10√2 даёт радиус 10 всем углам, одним шагом отмены.
    let from = corner_widget(&h, a, 0);
    h.drag(&mut tool, from, from + Vec2::new(10.0, 10.0), NONE);
    assert!((primitive(&h, a).uniform_corner_radius().unwrap() - 10.0).abs() < 1e-6);
    assert_eq!(h.selection, vec![a]);

    // Радиус всех углов не больше половины короткой стороны.
    let w = corner_widget(&h, a, 1);
    h.drag(&mut tool, w, w + Vec2::new(-500.0, 500.0), NONE);
    assert!((primitive(&h, a).uniform_corner_radius().unwrap() - 50.0).abs() < 1e-6);
    h.history.undo(&mut h.doc).unwrap();
    assert!((primitive(&h, a).uniform_corner_radius().unwrap() - 10.0).abs() < 1e-6);
}

#[test]
fn node_tool_picks_vertex_and_rounds_only_it() {
    let mut h = Harness::new();
    let mut star = Primitive::polygon(Point::new(100.0, 100.0), 80.0, 5);
    star.set_pinch(0.5);
    let a = h.add(Geometry::Primitive(star.clone()), filled());
    h.selection = vec![a];
    let mut tool = NodeTool::default();

    // Щелчок по вершине выбирает угол и не превращает фигуру в контур.
    let tip = star.vertices()[2];
    h.click(&mut tool, tip, NONE);
    assert_eq!(h.corner, Some((a, 2)));
    assert!(matches!(h.geometry(a), Geometry::Primitive(_)));

    // Кружок выбранного угла скругляет только его.
    let w = corner_widget(&h, a, 2);
    let c = star.corners()[2];
    h.drag(&mut tool, w, w + c.bisector * 10.0, NONE);
    let prim = primitive(&h, a);
    assert!((prim.corner_radius(2) - 10.0 * c.sin_half).abs() < 1e-6);
    assert_eq!(prim.corner_radius(0), 0.0);
    h.history.undo(&mut h.doc).unwrap();
    assert_eq!(primitive(&h, a), star);

    // Щелчок мимо вершин снимает выбор угла.
    h.click(&mut tool, Point::new(100.0, 110.0), NONE);
    assert_eq!(h.corner, None);

    // Протяжка острой вершины, как раньше, превращает фигуру в контур и двигает узел.
    h.drag(&mut tool, tip, tip + Vec2::new(5.0, 0.0), NONE);
    let Geometry::Bezier(path) = h.geometry(a) else { panic!("ожидался контур") };
    assert!(path.nodes.iter().any(|n| n.pos.distance(tip + Vec2::new(5.0, 0.0)) < 1e-6));
}

#[test]
fn small_shapes_have_no_corner_widgets() {
    let mut h = Harness::new();
    let a = h.add(rect(0.0, 0.0), filled());
    h.selection = vec![a];
    let ctx = ToolCtx {
        doc: &h.doc,
        layer: None,
        style: Style::default(),
        zoom: 1.0,
        smoothing: 0.0,
        selection: &h.selection,
        isolation: None,
        merged: false,
        keep_proportions: false,
        shape: ShapeParams::default(),
        corner: None,
        snap: None,
    };
    let overlay = SelectTool::default().overlay(&ctx);
    assert!(!overlay.handles.iter().any(|h| matches!(h, ud_tools::OverlayHandle::Corner { .. })));
}

#[test]
fn node_marquee_selects_nodes_that_move_together() {
    let mut h = Harness::new();
    let path = BezierPath {
        nodes: [(0.0, 0.0), (100.0, 0.0), (100.0, 100.0), (0.0, 100.0)]
            .into_iter()
            .map(|(x, y)| BezierNode::corner(Point::new(x, y)))
            .collect(),
        closed: false,
    };
    let a = h.add(Geometry::Bezier(path), Style::default());
    h.selection = vec![a];
    let mut tool = NodeTool::default();
    // Рамка по пустому месту вокруг двух правых узлов.
    h.drag(&mut tool, Point::new(90.0, -10.0), Point::new(110.0, 110.0), NONE);
    assert_eq!(h.selection, vec![a]);
    // Протяжка одного из выбранных узлов двигает оба.
    h.drag(&mut tool, Point::new(100.0, 0.0), Point::new(110.0, 0.0), NONE);
    let Geometry::Bezier(path) = h.geometry(a) else { panic!("ожидался контур") };
    let xs: Vec<f64> = path.nodes.iter().map(|n| n.pos.x).collect();
    assert_eq!(xs, vec![0.0, 110.0, 110.0, 0.0]);
    // Стрелка сдвигает выбранные узлы на пиксель.
    h.send(&mut tool, NUDGE);
    let Geometry::Bezier(path) = h.geometry(a) else { panic!("ожидался контур") };
    assert_eq!(path.nodes[2].pos, Point::new(111.0, 100.0));
    assert_eq!(path.nodes[0].pos, Point::ZERO);
}

#[test]
fn moving_selection_snaps_to_other_object_edge() {
    let mut h = Harness::new();
    let a = h.add(rect(200.0, 200.0), filled());
    let _b = h.add(rect(250.0, 300.0), filled());
    h.selection = vec![a];
    h.enable_snap();
    let mut tool = SelectTool::default();
    // Правый край a (220) уезжает к 247 — в 3 px от левого края b (250).
    h.drag(&mut tool, Point::new(210.0, 210.0), Point::new(237.0, 213.0), NONE);
    let bounds = h.geometry(a).to_bezpath().bounding_box();
    assert!((bounds.x1 - 250.0).abs() < 1e-9, "{bounds:?}");
    assert!((bounds.y0 - 203.0).abs() < 1e-9, "{bounds:?}");
    // С Ctrl привязки нет.
    let ctrl = Modifiers { ctrl: true, ..NONE };
    h.drag(&mut tool, Point::new(240.0, 213.0), Point::new(243.0, 213.0), ctrl);
    let bounds = h.geometry(a).to_bezpath().bounding_box();
    assert!((bounds.x1 - 253.0).abs() < 1e-9, "{bounds:?}");
}

#[test]
fn node_tool_selects_several_rectangle_corners() {
    let mut h = Harness::new();
    let a = h.add(Geometry::Primitive(Primitive::rect(Rect::new(0.0, 0.0, 100.0, 100.0))), filled());
    h.selection = vec![a];
    let mut tool = NodeTool::default();
    let shift = Modifiers { shift: true, ..NONE };
    // Щелчок по вершине и Shift+щелчок по второй, протяжка одной — едут обе.
    h.click(&mut tool, Point::new(100.0, 0.0), NONE);
    h.click(&mut tool, Point::new(100.0, 100.0), shift);
    h.drag(&mut tool, Point::new(100.0, 100.0), Point::new(120.0, 100.0), NONE);
    let xs = |h: &Harness| {
        let Geometry::Bezier(path) = h.geometry(a) else { panic!("ожидался контур") };
        let mut xs: Vec<f64> = path.nodes.iter().map(|n| n.pos.x).collect();
        xs.sort_by(f64::total_cmp);
        xs
    };
    assert_eq!(xs(&h), vec![0.0, 0.0, 120.0, 120.0]);
    h.history.undo(&mut h.doc).unwrap();
    assert!(matches!(h.geometry(a), Geometry::Primitive(_)));

    // Рамкой по левым вершинам живого прямоугольника.
    let mut tool = NodeTool::default();
    h.drag(&mut tool, Point::new(-10.0, -10.0), Point::new(10.0, 110.0), NONE);
    h.drag(&mut tool, Point::new(0.0, 0.0), Point::new(-30.0, 0.0), NONE);
    assert_eq!(xs(&h), vec![-30.0, -30.0, 100.0, 100.0]);
}

#[test]
fn mouse_panel_and_undo_share_one_angle() {
    use kurbo::ParamCurve;
    use ud_tools::transform::{mirror, rotate_by, rotation_center, selection_pose};
    let mut h = Harness::new();
    // несимметричная фигура: середина её рамки при повороте смещается, центр поворота — нет
    let path = kurbo::BezPath::from_svg("M0 0 L20 0 L0 20 Z").unwrap();
    let a = h.add(Geometry::Bezier(ud_model::BezierPath::from_bezpath(&path)), filled());
    h.selection = vec![a];
    let start = h.geometry(a);
    let mut tool = SelectTool::default();
    h.drag(&mut tool, Point::new(30.0, -10.0), Point::new(30.0, 30.0), NONE);
    assert!((selection_pose(&h.doc, &[a]).angle - 90.0).abs() < 1e-6, "мышь меняет угол объекта");
    h.history.undo(&mut h.doc).unwrap();
    assert_eq!(selection_pose(&h.doc, &[a]).angle, 0.0, "отмена возвращает и угол");
    h.history.redo(&mut h.doc).unwrap();

    // панель: 90 → 30 → 0 возвращает фигуру точно на место
    let center = rotation_center(&h.doc, &[a]).unwrap();
    for to in [30.0, 0.0] {
        let turn = to - selection_pose(&h.doc, &[a]).angle;
        let command = rotate_by(&h.doc, &[a], turn).unwrap();
        h.history.execute(&mut h.doc, Box::new(command)).unwrap();
        assert!((rotation_center(&h.doc, &[a]).unwrap() - center).hypot() < 1e-6);
        assert!((selection_pose(&h.doc, &[a]).angle - to).abs() < 1e-6);
    }
    let (now, was) = (h.geometry(a).to_bezpath(), start.to_bezpath());
    assert!(now.segments().zip(was.segments()).all(|(n, w)| (n.start() - w.start()).hypot() < 1e-6), "{now:?}");

    let command = rotate_by(&h.doc, &[a], 40.0).unwrap();
    h.history.execute(&mut h.doc, Box::new(command)).unwrap();
    let command = mirror(&h.doc, &[a], kurbo::Affine::FLIP_X).unwrap();
    h.history.execute(&mut h.doc, Box::new(command)).unwrap();
    assert!((selection_pose(&h.doc, &[a]).angle + 40.0).abs() < 1e-6, "отражение меняет знак угла");
}

#[test]
fn shift_turns_the_object_to_a_round_angle() {
    let mut h = Harness::new();
    let a = h.add(rect(0.0, 0.0), filled());
    h.selection = vec![a];
    let turn = ud_tools::transform::rotate_by(&h.doc, &[a], 7.0).unwrap();
    h.history.execute(&mut h.doc, Box::new(turn)).unwrap();
    let mut tool = SelectTool::default();
    h.drag(&mut tool, Point::new(30.0, -10.0), Point::new(34.0, 6.0), Modifiers { shift: true, ..NONE });
    let angle = ud_tools::transform::selection_pose(&h.doc, &[a]).angle;
    assert!((angle / 15.0 - (angle / 15.0).round()).abs() < 1e-6 && angle.abs() > 1.0, "{angle}");
}

#[test]
fn frame_turns_with_the_object_and_resizes_along_its_axes() {
    use ud_tools::transform::{rotate_by, selection_frame, selection_pose};
    let mut h = Harness::new();
    let a = h.add(Geometry::Primitive(Primitive::rect(Rect::new(0.0, 0.0, 40.0, 200.0))), filled());
    h.selection = vec![a];
    let turn = rotate_by(&h.doc, &[a], 30.0).unwrap();
    h.history.execute(&mut h.doc, Box::new(turn)).unwrap();
    let frame = selection_frame(&h.doc, &[a]).unwrap();
    assert!((frame.rect.width() - 40.0).abs() < 1e-6 && (frame.rect.height() - 200.0).abs() < 1e-6, "{frame:?}");

    // правая сторона на 10 вдоль оси объекта: растёт только ширина, прямые углы остаются
    let right = ud_tools::transform::HandleDir { x: 1, y: 0 };
    let from = frame.point(right);
    let mut tool = SelectTool::default();
    h.drag(&mut tool, from, from + kurbo::Vec2::from_angle(30.0_f64.to_radians()) * 10.0, NONE);
    let wide = selection_frame(&h.doc, &[a]).unwrap();
    assert!((wide.rect.width() - 50.0).abs() < 1e-6 && (wide.rect.height() - 200.0).abs() < 1e-6, "{wide:?}");
    assert!((h.geometry(a).guess_angle() - 30.0).abs() < 1e-6, "фигура не перекосилась");

    // за верхней стороной — наклон; поле «Наклон» возвращает его в 0
    let [p, q, ..] = wide.corners();
    let top = p.lerp(q, 0.3) + kurbo::Vec2::from_angle(-60.0_f64.to_radians()) * 8.0;
    h.drag(&mut tool, top, top + kurbo::Vec2::from_angle(30.0_f64.to_radians()) * 50.0, NONE);
    let pose = selection_pose(&h.doc, &[a]);
    assert!((pose.angle - 30.0).abs() < 1e-6 && (pose.skew - 0.25_f64.atan().to_degrees()).abs() < 1e-6, "{pose:?}");
    let back = ud_tools::transform::skew_to(&h.doc, &[a], 0.0).unwrap();
    h.history.execute(&mut h.doc, Box::new(back)).unwrap();
    assert!((h.geometry(a).guess_angle() - 30.0).abs() < 1e-6);
    let straight = selection_frame(&h.doc, &[a]).unwrap().rect;
    assert!((straight.width() - 50.0).abs() < 1e-6 && (straight.height() - 200.0).abs() < 1e-6, "{straight:?}");
}
