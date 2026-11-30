use kurbo::Point;
use serde_json::Value;
use std::fs;
use ud_export::ukey::format::{self, Project};
use ud_export::{Exporter, PngLayersExporter, UkeyExporter};
use ud_model::command::{AddNode, SetNodeProps};
use ud_model::{BezierNode, BezierPath, Canvas, Document, Geometry, History, Node, Style};

fn sample_doc() -> (Document, History) {
    let mut doc = Document::new(Canvas { width: 200, height: 100, background: None });
    let mut history = History::default();
    let body = doc.layers()[0];
    let line = |a: (f64, f64), b: (f64, f64)| {
        Geometry::Bezier(BezierPath {
            nodes: vec![BezierNode::corner(Point::new(a.0, a.1)), BezierNode::corner(Point::new(b.0, b.1))],
            closed: false,
        })
    };
    history
        .execute(
            &mut doc,
            Box::new(AddNode::new(
                "",
                Node::shape("a", line((10.0, 10.0), (50.0, 50.0)), Style::default()),
                Some(body),
                None,
            )),
        )
        .unwrap();
    history.execute(&mut doc, Box::new(AddNode::new("", Node::layer("Голова"), None, None))).unwrap();
    let head = doc.layers()[1];
    history
        .execute(
            &mut doc,
            Box::new(AddNode::new(
                "",
                Node::shape("b", line((150.0, 20.0), (170.0, 40.0)), Style::default()),
                Some(head),
                None,
            )),
        )
        .unwrap();
    (doc, history)
}

#[test]
fn new_ukey_matches_spec_rules() {
    let (doc, _) = sample_doc();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("Герой.ukey");
    let report = UkeyExporter::default().export(&doc, &path).unwrap();
    assert_eq!(report.created, 2);

    let json: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    assert_eq!(json["version"], 1);
    assert_eq!(json["rig"]["parts"][0], serde_json::json!({ "value": null, "version": 0 }));
    assert_eq!(json["rig"]["parts"][1]["version"], 1);
    assert_eq!(json["rig"]["roots"].as_array().unwrap().len(), 2);
    assert_eq!(json["canvas"]["origin"], serde_json::json!([100.0, 88.0]));

    let project: Project = serde_json::from_value(json.clone()).unwrap();
    format::validate(&project).unwrap();

    // Спрайт лежит относительно .ukey и является PNG размером с холст.
    let sprite = json["rig"]["parts"][2]["value"]["sprite"].as_str().unwrap();
    assert!(sprite.starts_with("герой_parts/") && sprite.ends_with("_голова.png"), "{sprite}");
    let png = fs::read(dir.path().join(sprite)).unwrap();
    assert_eq!(&png[1..4], b"PNG");
    assert_eq!(u32::from_be_bytes(png[16..20].try_into().unwrap()), 200);

    // pivot — центр содержимого, pos = pivot − origin (изображение у −origin).
    let part = &json["rig"]["parts"][2]["value"];
    let pivot = part["pivot"].as_array().unwrap();
    let pos = part["base"]["pos"].as_array().unwrap();
    let px = pivot[0].as_f64().unwrap();
    assert!((159.0..=161.0).contains(&px), "pivot.x = {px}");
    assert!((pos[0].as_f64().unwrap() - (px - 100.0)).abs() < 1e-3);
    assert_eq!(part["z"], 1);
}

#[test]
fn reexport_keeps_animation_and_unknown_fields() {
    let (mut doc, mut history) = sample_doc();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("hero.ukey");
    UkeyExporter::default().export(&doc, &path).unwrap();

    // Аниматор правит проект в UKeyAnimate: pivot, z, своё поле и состояние.
    let mut json: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    json["rig"]["parts"][1]["value"]["pivot"] = serde_json::json!([1.0, 2.0]);
    json["rig"]["parts"][1]["value"]["locked"] = Value::Bool(true);
    json["guides"] = serde_json::json!({ "vertical": [5.0], "horizontal": [] });
    json["rig"]["states"][0]["length"] = Value::from(16);
    fs::write(&path, serde_json::to_vec(&json).unwrap()).unwrap();

    // Художник переименовывает слой и добавляет новый.
    let body = doc.layers()[0];
    let mut props = doc.node(body).unwrap().props();
    props.name = "Тело".into();
    history.execute(&mut doc, Box::new(SetNodeProps::new(body, props))).unwrap();
    history.execute(&mut doc, Box::new(AddNode::new("", Node::layer("Хвост"), None, None))).unwrap();

    let report = UkeyExporter::default().export(&doc, &path).unwrap();
    assert_eq!((report.created, report.updated), (1, 2));

    let json: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    let part = &json["rig"]["parts"][1]["value"];
    assert_eq!(part["name"], "Тело");
    assert_eq!(part["pivot"], serde_json::json!([1.0, 2.0]));
    assert_eq!(part["locked"], true);
    assert_eq!(json["guides"]["vertical"][0], 5.0);
    assert_eq!(json["rig"]["states"][0]["length"], 16);
    assert_eq!(json["rig"]["parts"].as_array().unwrap().len(), 4);
    assert_eq!(json["rig"]["parts"][3]["value"]["z"], 2);

    let new_sprite = part["sprite"].as_str().unwrap();
    assert!(new_sprite.ends_with("_тело.png"));
    let sprites: Vec<_> = fs::read_dir(dir.path().join("hero_parts")).unwrap().collect();
    assert_eq!(sprites.len(), 3, "старый PNG переименованного слоя удалён");

    let project: Project = serde_json::from_value(json).unwrap();
    format::validate(&project).unwrap();
}

#[test]
fn refuses_newer_ukey_versions() {
    let (doc, _) = sample_doc();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("future.ukey");
    fs::write(&path, br#"{"version": 2, "fps": 12, "rig": {"parts": [], "roots": [], "states": []}}"#).unwrap();
    let err = UkeyExporter::default().export(&doc, &path).unwrap_err();
    assert!(err.to_string().contains("версии 2"), "{err}");
}

#[test]
fn reads_spec_example_and_adds_parts() {
    let example = r#"{
      "version": 1, "fps": 12,
      "canvas": { "width": 200, "height": 230, "origin": [100.0, 175.0] },
      "export_canvas": true,
      "rig": {
        "parts": [
          { "value": null, "version": 0 },
          { "value": { "name": "Тело", "parent": null, "children": [ { "idx": 2, "version": 1 } ],
              "sprite": "parts/body.png", "pivot": [30.0, 45.0],
              "base": { "pos": [0.0, -60.0], "rot": 0.0, "scale": [1.0, 1.0] }, "z": 0, "visible": true }, "version": 1 },
          { "value": { "name": "Голова", "parent": { "idx": 1, "version": 1 }, "children": [],
              "sprite": "parts/head.png", "pivot": [28.0, 50.0],
              "base": { "pos": [30.0, 4.0], "rot": 0.0, "scale": [1.0, 1.0] }, "z": 1, "visible": true }, "version": 1 },
          { "value": null, "version": 2 }
        ],
        "roots": [ { "idx": 1, "version": 1 } ],
        "states": [ { "name": "idle", "length": 16, "looped": true,
            "overrides": [ { "value": null, "version": 0 } ],
            "tracks": [ { "value": null, "version": 0 }, { "value": null, "version": 0 },
              { "value": { "pos": { "keys": [] }, "rot": { "keys": [] }, "scale": { "keys": [] } }, "version": 1 } ] } ]
      }
    }"#;
    let (doc, _) = sample_doc();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("example.ukey");
    fs::write(&path, example).unwrap();
    UkeyExporter::default().export(&doc, &path).unwrap();

    let project: Project = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    format::validate(&project).unwrap();
    // Свободный слот 3 (версия 2) занят с версией 3, второй слой дописан в конец.
    assert_eq!(project.rig.parts[3].version, 3);
    assert_eq!(project.rig.parts[4].version, 1);
    assert_eq!(project.rig.roots.len(), 3);
    assert_eq!(project.rig.parts[1].value.as_ref().unwrap().children.len(), 1);
}

#[test]
fn png_layers_with_manifest() {
    let (doc, _) = sample_doc();
    let dir = tempfile::tempdir().unwrap();
    let report = PngLayersExporter.export(&doc, dir.path()).unwrap();
    assert_eq!(report.files.len(), 3);
    let manifest: Value = serde_json::from_slice(&fs::read(dir.path().join("layers.json")).unwrap()).unwrap();
    assert_eq!(manifest["layers"][1]["name"], "Голова");
    assert_eq!(manifest["layers"][1]["file"], "01_голова.png");
}
