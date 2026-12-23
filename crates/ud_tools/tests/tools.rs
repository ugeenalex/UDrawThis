use kurbo::Point;
use ud_model::{Document, Geometry, History, NodeKind, NodeType, Style};
use ud_tools::{InputEvent, Modifiers, PenTool, PencilTool, PointerEvent, ShapeParams, Tool, ToolCtx, ToolKey};

fn ev(x: f64, y: f64) -> PointerEvent {
    PointerEvent { pos: Point::new(x, y), pressure: 1.0, time: 0.0, mods: Modifiers::default() }
}

fn ctx(doc: &Document) -> ToolCtx<'_> {
    ToolCtx {
        doc,
        layer: doc.layers().first().copied(),
        style: Style::default(),
        zoom: 1.0,
        smoothing: 0.5,
        selection: &[],
        isolation: None,
        merged: false,
        keep_proportions: false,
        shape: ShapeParams::default(),
        corner: None,
        snap: None,
    }
}

fn run(doc: &mut Document, tool: &mut dyn Tool, events: &[InputEvent]) {
    let mut history = History::default();
    for e in events {
        let out = tool.on_event(e, &ctx(doc));
        for cmd in out.commands {
            history.execute(doc, cmd).unwrap();
        }
    }
}

fn only_shape(doc: &Document) -> Geometry {
    let layer = doc.layers()[0];
    let children = doc.children_of(Some(layer));
    assert_eq!(children.len(), 1, "ожидалась одна фигура");
    match &doc.node(children[0]).unwrap().kind {
        NodeKind::Shape { geometry, .. } => geometry.clone(),
        NodeKind::Layer { .. } | NodeKind::Group { .. } => panic!("ожидалась фигура"),
    }
}

#[test]
fn pencil_creates_fitted_freehand_shape() {
    let mut doc = Document::default();
    let mut events = vec![InputEvent::Down(ev(0.0, 0.0))];
    events.extend((1..100).map(|i| {
        let x = f64::from(i);
        InputEvent::Move { ev: ev(x, (x / 10.0).sin() * 20.0), pressed: true }
    }));
    events.push(InputEvent::Up(ev(100.0, (10.0f64).sin() * 20.0)));
    run(&mut doc, &mut PencilTool::default(), &events);

    let Geometry::Freehand { samples, fitted, .. } = only_shape(&doc) else { panic!("ожидался Freehand") };
    assert_eq!(samples.len(), 101);
    assert!(fitted.nodes.len() >= 2 && fitted.nodes.len() < 30, "узлов: {}", fitted.nodes.len());
    assert_eq!(fitted.nodes.last().unwrap().pos, Point::new(100.0, (10.0f64).sin() * 20.0));
}

#[test]
fn pencil_click_makes_a_dot() {
    let mut doc = Document::default();
    run(&mut doc, &mut PencilTool::default(), &[InputEvent::Down(ev(5.0, 5.0)), InputEvent::Up(ev(5.0, 5.0))]);
    assert!(matches!(only_shape(&doc), Geometry::Freehand { .. }));
}

#[test]
fn pen_builds_and_closes_path() {
    let mut doc = Document::default();
    let mut tool = PenTool::default();
    run(
        &mut doc,
        &mut tool,
        &[
            InputEvent::Down(ev(0.0, 0.0)),
            InputEvent::Up(ev(0.0, 0.0)),
            InputEvent::Down(ev(50.0, 0.0)),
            InputEvent::Move { ev: ev(60.0, 10.0), pressed: true },
            InputEvent::Up(ev(60.0, 10.0)),
            InputEvent::Down(ev(50.0, 50.0)),
            InputEvent::Up(ev(50.0, 50.0)),
            InputEvent::Down(ev(1.0, 1.0)), // рядом с первым узлом — замыкание
        ],
    );
    let Geometry::Bezier(path) = only_shape(&doc) else { panic!("ожидался Bezier") };
    assert!(path.closed);
    assert_eq!(path.nodes.len(), 3);
    assert_eq!(path.nodes[1].kind, NodeType::Smooth);
    assert!(!tool.is_active());
}

#[test]
fn pen_enter_commits_open_path_and_escape_cancels() {
    let mut doc = Document::default();
    let mut tool = PenTool::default();
    let clicks = [
        InputEvent::Down(ev(0.0, 0.0)),
        InputEvent::Up(ev(0.0, 0.0)),
        InputEvent::Down(ev(30.0, 0.0)),
        InputEvent::Up(ev(30.0, 0.0)),
    ];
    run(&mut doc, &mut tool, &[&clicks[..], &[InputEvent::Key(ToolKey::Escape)]].concat());
    assert!(doc.children_of(doc.layers().first().copied()).is_empty());

    run(&mut doc, &mut tool, &[&clicks[..], &[InputEvent::Key(ToolKey::Enter)]].concat());
    let Geometry::Bezier(path) = only_shape(&doc) else { panic!("ожидался Bezier") };
    assert!(!path.closed);
}

#[test]
fn locked_layer_rejects_drawing() {
    let mut doc = Document::default();
    let layer = doc.layers()[0];
    doc.set_locked(layer, true).unwrap();
    let out = PencilTool::default().on_event(&InputEvent::Down(ev(0.0, 0.0)), &ctx(&doc));
    assert!(out.status.unwrap().contains("заблокирован"));
}

#[test]
fn locked_or_hidden_folder_rejects_drawing() {
    use ud_model::{
        Node,
        command::{AddNode, Command},
    };
    let mut doc = Document::default();
    AddNode::new("", Node::folder("F"), None, None).apply(&mut doc).unwrap();
    let folder = *doc.layers().last().unwrap();
    AddNode::new("", Node::layer("L"), Some(folder), None).apply(&mut doc).unwrap();
    let layer = doc.children_of(Some(folder))[0];
    let status = |doc: &Document| {
        let ctx = ToolCtx { layer: Some(layer), ..ctx(doc) };
        PencilTool::default().on_event(&InputEvent::Down(ev(0.0, 0.0)), &ctx).status
    };
    assert_eq!(status(&doc), None);
    doc.set_locked(folder, true).unwrap();
    assert_eq!(status(&doc).unwrap(), "Папка «F» заблокирована");
    // Замок у слоя снимает и блокировку папки: слой снова доступен.
    doc.set_locked(layer, true).unwrap();
    doc.unlock(layer).unwrap();
    assert!(doc.is_editable(layer) && !doc.is_locked(folder));
    assert_eq!(status(&doc), None);
    doc.set_visible(folder, false).unwrap();
    assert_eq!(status(&doc).unwrap(), "Папка «F» скрыта");
}

#[test]
fn size_lock_applies_to_frame_handles() {
    use ud_model::{Node, Primitive, command::AddNode};
    use ud_tools::SelectTool;
    // Ручка правого края рамки 100×50 тянется на 200: замок и Shift по отдельности
    // сохраняют пропорции, вместе — отменяют друг друга.
    for (lock, shift, height) in [(false, false, 50.0), (true, false, 100.0), (false, true, 100.0), (true, true, 50.0)]
    {
        let mut doc = Document::default();
        let layer = doc.layers()[0];
        let rect = Geometry::Primitive(Primitive::rect(kurbo::Rect::new(0.0, 0.0, 100.0, 50.0)));
        let add = AddNode::new("", Node::shape("r", rect, Style::default()), Some(layer), None);
        History::default().execute(&mut doc, Box::new(add)).unwrap();
        let selection = [doc.children_of(Some(layer))[0]];
        let mut tool = SelectTool::default();
        let mods = Modifiers { shift, ..Modifiers::default() };
        let mut send = |doc: &mut Document, event: InputEvent| {
            let ctx = ToolCtx { selection: &selection, keep_proportions: lock, ..ctx(doc) };
            let out = tool.on_event(&event, &ctx);
            for mut command in out.commands {
                command.apply(doc).unwrap();
            }
        };
        send(&mut doc, InputEvent::Down(PointerEvent { mods, ..ev(100.0, 25.0) }));
        send(&mut doc, InputEvent::Move { ev: PointerEvent { mods, ..ev(200.0, 25.0) }, pressed: true });
        let b = kurbo::Shape::bounding_box(&doc.shape(selection[0]).unwrap().0.to_bezpath());
        assert!((b.width() - 200.0).abs() < 1e-6 && (b.height() - height).abs() < 1e-6, "{lock} {shift} {b:?}");
    }
}

#[test]
fn shape_tool_square_from_center() {
    use ud_tools::{ShapeKind, ShapeTool};
    let mut doc = Document::default();
    let mods = Modifiers { shift: true, alt: true, ctrl: false };
    let at = |x, y| PointerEvent { mods, ..ev(x, y) };
    run(
        &mut doc,
        &mut ShapeTool::new(ShapeKind::Rectangle),
        &[
            InputEvent::Down(at(10.0, 10.0)),
            InputEvent::Move { ev: at(30.0, 15.0), pressed: true },
            InputEvent::Up(at(30.0, 15.0)),
        ],
    );
    let Geometry::Primitive(ud_model::Primitive::Rect { rect, .. }) = only_shape(&doc) else {
        panic!("ожидался прямоугольник")
    };
    assert_eq!(rect, kurbo::Rect::new(-10.0, -10.0, 30.0, 30.0));
}

#[test]
fn shape_tool_click_without_drag_adds_nothing() {
    use ud_tools::{ShapeKind, ShapeTool};
    let mut doc = Document::default();
    run(
        &mut doc,
        &mut ShapeTool::new(ShapeKind::Ellipse),
        &[InputEvent::Down(ev(5.0, 5.0)), InputEvent::Up(ev(5.0, 5.0))],
    );
    assert!(doc.children_of(doc.layers().first().copied()).is_empty());
}

#[test]
fn triangle_tool_draws_rounded_star_with_params() {
    let mut doc = Document::default();
    let mut history = History::default();
    let mut tool = ud_tools::ShapeTool::new(ud_tools::ShapeKind::Triangle);
    let mut c = ctx(&doc);
    c.shape = ShapeParams { sides: 5, pinch: 0.5, corner: 2.0 };
    let out = tool.on_event(&InputEvent::Down(ev(0.0, 0.0)), &c);
    assert!(out.commands.is_empty());
    tool.on_event(&InputEvent::Move { ev: ev(50.0, 50.0), pressed: true }, &c);
    let out = tool.on_event(&InputEvent::Up(ev(100.0, 100.0)), &c);
    // Созданная фигура выделяется приложением: инструмент называет её родителя.
    assert_eq!(out.select_created, doc.layers().first().copied());
    for cmd in out.commands {
        history.execute(&mut doc, cmd).unwrap();
    }
    let id = doc.shapes_in(doc.layers()[0])[0];
    assert_eq!(doc.node(id).unwrap().name, "Звезда");
    let Geometry::Primitive(prim) = doc.shape(id).unwrap().0 else { panic!() };
    assert_eq!(prim.corner_count(), 10);
    assert_eq!(prim.uniform_corner_radius(), Some(2.0));
}

#[test]
fn shape_tool_rounds_selected_shape_without_switching_tools() {
    let mut doc = Document::default();
    let mut history = History::default();
    let mut tool = ud_tools::ShapeTool::new(ud_tools::ShapeKind::Rectangle);
    let out = {
        let c = ctx(&doc);
        tool.on_event(&InputEvent::Down(ev(0.0, 0.0)), &c);
        tool.on_event(&InputEvent::Up(ev(200.0, 100.0)), &c)
    };
    for cmd in out.commands {
        history.execute(&mut doc, cmd).unwrap();
    }
    let id = doc.shapes_in(doc.layers()[0])[0];
    let selection = [id];
    // Кружок левого верхнего угла: на биссектрисе в 14 px от вершины.
    let widget = Point::new(14.0 * std::f64::consts::FRAC_1_SQRT_2, 14.0 * std::f64::consts::FRAC_1_SQRT_2);
    let events = [
        InputEvent::Down(ev(widget.x, widget.y)),
        InputEvent::Move { ev: ev(widget.x + 10.0, widget.y + 10.0), pressed: true },
        InputEvent::Up(ev(widget.x + 10.0, widget.y + 10.0)),
    ];
    for e in &events {
        let mut c = ctx(&doc);
        c.selection = &selection;
        let out = tool.on_event(e, &c);
        assert!(out.select_created.is_none(), "протяжка кружка не рисует новую фигуру");
        for cmd in out.commands {
            history.execute(&mut doc, cmd).unwrap();
        }
    }
    assert_eq!(doc.shapes_in(doc.layers()[0]).len(), 1);
    let Geometry::Primitive(prim) = doc.shape(id).unwrap().0 else { panic!() };
    assert!((prim.uniform_corner_radius().unwrap() - 10.0).abs() < 1e-6);
}
