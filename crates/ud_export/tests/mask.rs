//! Слой-маска: холст, PNG по слоям, SVG и UKeyAnimate.

use kurbo::{Affine, Rect};
use ud_export::Exporter;
use ud_model::command::{AddNode, SetMask};
use ud_model::{Canvas, Document, Geometry, History, Node, NodeId, Paint, Primitive, Rgba, Style};
use ud_render_cpu::render_to_pixmap;
use ud_scene::{SceneOptions, bounds, build_document};

fn add(doc: &mut Document, history: &mut History, node: Node, parent: Option<NodeId>) -> NodeId {
    let before = doc.children_of(parent).to_vec();
    history.execute(doc, Box::new(AddNode::new("", node, parent, None))).unwrap();
    *doc.children_of(parent).iter().find(|c| !before.contains(c)).unwrap()
}

fn rect(r: Rect, color: Rgba) -> Node {
    let style = Style { fill: Some(Paint::Solid(color)), stroke: None, ..Style::default() };
    Node::shape("r", Geometry::Primitive(Primitive::rect(r)), style)
}

/// Маска 10…50 (правая половина полупрозрачная), в ней слой с красным квадратом 0…40.
fn masked() -> (Document, History, NodeId, NodeId) {
    let (mut doc, mut history) =
        (Document::new(Canvas { width: 64, height: 64, ..Canvas::default() }), History::default());
    doc.canvas.background = None;
    let mask = add(&mut doc, &mut history, Node::layer("маска"), None);
    let inner = add(&mut doc, &mut history, Node::layer("рисунок"), Some(mask));
    // фигуры маски добавлены позже вложенного слоя: порядок отрисовки от этого не зависит
    add(&mut doc, &mut history, rect(Rect::new(10.0, 10.0, 30.0, 50.0), Rgba::BLACK), Some(mask));
    add(&mut doc, &mut history, rect(Rect::new(30.0, 10.0, 50.0, 50.0), Rgba::new(0.0, 0.0, 1.0, 0.5)), Some(mask));
    add(&mut doc, &mut history, rect(Rect::new(0.0, 0.0, 40.0, 40.0), Rgba::new(1.0, 0.0, 0.0, 1.0)), Some(inner));
    history.execute(&mut doc, Box::new(SetMask::new(mask, true))).unwrap();
    doc.validate().unwrap();
    (doc, history, mask, inner)
}

#[test]
fn mask_clips_nested_layers_by_alpha() {
    let (mut doc, mut history, mask, _) = masked();
    let render = |doc: &Document| {
        let ops = build_document(doc, SceneOptions::default());
        (render_to_pixmap(&ops, 64, 64, Affine::IDENTITY).unwrap(), bounds(&ops).unwrap())
    };
    let (px, area) = render(&doc);
    let at = |x, y| px.pixel(x, y).map(|p| (p.red(), p.blue(), p.alpha())).unwrap();
    assert_eq!(at(20, 20), (255, 0, 255), "под непрозрачной маской");
    assert!((126..=129).contains(&at(35, 20).2), "полупрозрачная маска: {:?}", at(35, 20));
    assert_eq!((at(5, 5).2, at(20, 45).2), (0, 0), "вне маски и там, где в ней пусто");
    assert_eq!(area, Rect::new(10.0, 10.0, 40.0, 40.0));
    // без маски вложенный слой рисуется поверх фигур своего родителя целиком
    history.execute(&mut doc, Box::new(SetMask::new(mask, false))).unwrap();
    let (px, _) = render(&doc);
    assert_eq!((px.pixel(5, 5).unwrap().red(), px.pixel(20, 45).unwrap().alpha()), (255, 255));
    history.undo(&mut doc).unwrap();
    assert!(doc.node(mask).unwrap().is_mask());
}

#[test]
fn layers_and_svg_keep_the_clip() {
    let (doc, _, _, inner) = masked();
    let opts = ud_export::ImageOptions::default();
    let image = ud_export::render_nodes(&doc, &[inner], &opts).unwrap().unwrap();
    assert_eq!(image.size(), [30, 30], "слой обрезан маской");
    let ops = build_document(&doc, SceneOptions::default());
    let (svg, _) = ud_export::svg::document(&ops, Rect::new(0.0, 0.0, 64.0, 64.0), [64, 64]);
    assert_eq!((svg.matches("<g").count(), svg.matches("</g>").count()), (2, 2), "{svg}");
    assert!(svg.contains("<g mask=\"url(#m1)\">") && svg.contains("<mask id=\"m1\""), "{svg}");
    assert!(!svg.contains("#0000ff"), "форма маски — белая: {svg}");
}

#[test]
fn ukey_gets_a_mask_part_with_children() {
    let (mut doc, mut history, mask, _) = masked();
    let dir = std::env::temp_dir().join(format!("udrawthis-mask-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("m.ukey");
    let parts = |path: &std::path::Path| {
        let json: serde_json::Value = serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
        let slots = json["rig"]["parts"].as_array().unwrap().clone();
        slots
            .into_iter()
            .map(|s| s["value"].clone())
            .filter(|v| v["name"] == "маска" || v["name"] == "рисунок")
            .collect::<Vec<_>>()
    };
    let exporter = ud_export::UkeyExporter::default();
    exporter.export(&doc, &path).unwrap();
    let list = parts(&path);
    assert_eq!(list.len(), 2);
    assert_eq!((list[0]["mask"].as_bool(), list[0]["children"].as_array().unwrap().len()), (Some(true), 1));
    assert!(list[1].get("mask").is_none() && !list[1]["parent"].is_null());
    // вложенная часть — весь рисунок: обрезает его уже UKeyAnimate
    let sprite = dir.join(list[1]["sprite"].as_str().unwrap());
    assert_eq!(ud_render_cpu::tiny_skia::Pixmap::load_png(sprite).unwrap().width(), 40);
    // сняли маску здесь — снимается и в проекте
    history.execute(&mut doc, Box::new(SetMask::new(mask, false))).unwrap();
    exporter.export(&doc, &path).unwrap();
    assert!(parts(&path).iter().all(|p| p.get("mask").is_none()));
    std::fs::remove_dir_all(dir).unwrap();
}
