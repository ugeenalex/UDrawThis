use kurbo::Point;
use ud_model::{Document, Geometry, History, NodeKind, NodeType, Style};
use ud_tools::{InputEvent, Modifiers, PenTool, PencilTool, PointerEvent, Tool, ToolCtx, ToolKey};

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
        NodeKind::Layer { .. } => panic!("ожидалась фигура"),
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
    let mut props = doc.node(layer).unwrap().props();
    props.locked = true;
    History::default().execute(&mut doc, Box::new(ud_model::command::SetNodeProps::new(layer, props))).unwrap();
    let out = PencilTool::default().on_event(&InputEvent::Down(ev(0.0, 0.0)), &ctx(&doc));
    assert!(out.status.unwrap().contains("заблокирован"));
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
