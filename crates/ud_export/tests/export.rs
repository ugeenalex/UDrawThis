use kurbo::Point;
use serde_json::Value;
use std::fs;
use ud_export::ukey::format::{self, Project};
use ud_export::{Exporter, PngLayersExporter, UkeyExporter};
use ud_model::command::{AddNode, SetNodeProps};
use ud_model::{BezierNode, BezierPath, Canvas, Document, Geometry, History, Node, Style};

fn sample_doc() -> (Document, History) {
    let mut doc = Document::new(Canvas { width: 200, height: 100, background: None, export_canvas: true });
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

    // Спрайт лежит относительно .ukey и обрезан по рисунку слоя (линия 150…170 по x).
    let sprite = json["rig"]["parts"][2]["value"]["sprite"].as_str().unwrap();
    assert!(sprite.starts_with("герой_parts/") && sprite.ends_with("_голова.png"), "{sprite}");
    let [w, h] = png_size(&dir.path().join(sprite));
    assert!((20..=26).contains(&w) && (20..=26).contains(&h), "{w}×{h}");

    // pivot — центр картинки, а центр картинки на холсте (~160, ~30) лежит в мире у (60, −58).
    let part = &json["rig"]["parts"][2]["value"];
    let pivot = vec2(&part["pivot"]);
    let pos = vec2(&part["base"]["pos"]);
    assert!((pivot[0] - f64::from(w) / 2.0).abs() < 1e-3 && (pivot[1] - f64::from(h) / 2.0).abs() < 1e-3);
    assert!((pos[0] - 60.0).abs() <= 1.0 && (pos[1] + 58.0).abs() <= 1.0, "pos = {pos:?}");
    assert_eq!(part["z"], 1);
}

fn png_size(path: &std::path::Path) -> [u32; 2] {
    let png = fs::read(path).unwrap();
    assert_eq!(&png[1..4], b"PNG");
    [16, 20].map(|at| u32::from_be_bytes(png[at..at + 4].try_into().unwrap()))
}

fn vec2(v: &Value) -> [f64; 2] {
    [v[0].as_f64().unwrap(), v[1].as_f64().unwrap()]
}

#[test]
fn moved_drawing_keeps_part_in_place() {
    let (mut doc, mut history) = sample_doc();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("hero.ukey");
    UkeyExporter::default().export(&doc, &path).unwrap();

    // Аниматор повесил на «Голову» ребёнка и включил маску.
    let mut json: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    let head_pivot = vec2(&json["rig"]["parts"][2]["value"]["pivot"]);
    json["rig"]["parts"][2]["value"]["effect"] = serde_json::json!({ "gradient": { "on": true, "from": [1.0, 2.0] } });
    json["rig"]["parts"][2]["value"]["children"] = serde_json::json!([{ "idx": 3, "version": 1 }]);
    json["rig"]["parts"].as_array_mut().unwrap().push(serde_json::json!({ "version": 1, "value": {
        "name": "Глаз", "parent": { "idx": 2, "version": 1 }, "children": [], "sprite": null,
        "pivot": [0.0, 0.0], "base": { "pos": [5.0, 5.0], "rot": 0.0, "scale": [1.0, 1.0] }, "z": 5, "visible": true } }));
    fs::write(&path, serde_json::to_vec(&json).unwrap()).unwrap();

    // Художник дорисовывает в «Голове» линию левее и выше: обрезка расширяется на (−20, −10).
    let head = doc.layers()[1];
    let line = Geometry::Bezier(BezierPath {
        nodes: vec![BezierNode::corner(Point::new(130.0, 10.0)), BezierNode::corner(Point::new(140.0, 15.0))],
        closed: false,
    });
    history
        .execute(&mut doc, Box::new(AddNode::new("", Node::shape("c", line, Style::default()), Some(head), None)))
        .unwrap();
    UkeyExporter::default().export(&doc, &path).unwrap();

    let json: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    let part = &json["rig"]["parts"][2]["value"];
    let shift = [vec2(&part["pivot"])[0] - head_pivot[0], vec2(&part["pivot"])[1] - head_pivot[1]];
    assert!((19.0..=21.0).contains(&shift[0]) && (9.0..=11.0).contains(&shift[1]), "shift = {shift:?}");
    let from = vec2(&part["effect"]["gradient"]["from"]);
    assert_eq!(from, [1.0 + shift[0], 2.0 + shift[1]]);
    assert_eq!(vec2(&part["effect"]["gradient"]["to"]), [shift[0], 50.0 + shift[1]]);
    assert_eq!(vec2(&json["rig"]["parts"][3]["value"]["base"]["pos"]), [5.0 + shift[0], 5.0 + shift[1]]);

    let project: Project = serde_json::from_value(json).unwrap();
    format::validate(&project).unwrap();
}

#[test]
fn legacy_full_canvas_export_is_rebased() {
    let (doc, _) = sample_doc();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("hero.ukey");
    UkeyExporter::default().export(&doc, &path).unwrap();
    // Экспорт до 0.8.2: PNG размером с холст, pivot в координатах холста, файла компаньона нет.
    let mut json: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    let pivot = vec2(&json["rig"]["parts"][2]["value"]["pivot"]);
    let pos = vec2(&json["rig"]["parts"][2]["value"]["base"]["pos"]);
    let legacy = [pos[0] + 100.0, pos[1] + 88.0];
    json["rig"]["parts"][2]["value"]["pivot"] = serde_json::json!(legacy);
    fs::write(&path, serde_json::to_vec(&json).unwrap()).unwrap();
    fs::remove_file(dir.path().join("hero_parts/udrawthis.json")).unwrap();

    UkeyExporter::default().export(&doc, &path).unwrap();
    let json: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    let part = &json["rig"]["parts"][2]["value"];
    assert_eq!(vec2(&part["pivot"]), pivot, "pivot переведён в пиксели обрезанной картинки");
    assert_eq!(vec2(&part["base"]["pos"]), pos);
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
    let sprites = fs::read_dir(dir.path().join("hero_parts"))
        .unwrap()
        .filter(|e| e.as_ref().unwrap().path().extension().is_some_and(|x| x == "png"))
        .count();
    assert_eq!(sprites, 3, "старый PNG переименованного слоя удалён");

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
    let report = PngLayersExporter::default().export(&doc, dir.path()).unwrap();
    assert_eq!(report.files.len(), 3);
    let manifest: Value = serde_json::from_slice(&fs::read(dir.path().join("layers.json")).unwrap()).unwrap();
    assert_eq!(manifest["layers"][1]["name"], "Голова");
    assert_eq!(manifest["layers"][1]["file"], "01_голова.png");
}

/// Мировая точка pivot части: сумма (pos − pivot) родителей плюс её pos.
fn world_pos(json: &Value, idx: u64) -> [f64; 2] {
    let part = &json["rig"]["parts"][idx as usize]["value"];
    let mut pos = vec2(&part["base"]["pos"]);
    let mut parent = part["parent"].clone();
    while let Some(i) = parent["idx"].as_u64() {
        let p = &json["rig"]["parts"][i as usize]["value"];
        let (ppos, pivot) = (vec2(&p["base"]["pos"]), vec2(&p["pivot"]));
        pos = [pos[0] + ppos[0] - pivot[0], pos[1] + ppos[1] - pivot[1]];
        parent = p["parent"].clone();
    }
    pos
}

#[test]
fn folder_becomes_parent_part() {
    use ud_model::command::ReparentNode;
    let (mut doc, mut history) = sample_doc();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("hero.ukey");
    UkeyExporter::default().export(&doc, &path).unwrap();
    let before: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    let head_world = world_pos(&before, 2);

    // «Голову» кладут в папку «Верх» и экспортируют повторно.
    let head = doc.layers()[1];
    history.execute(&mut doc, Box::new(AddNode::new("", Node::folder("Верх"), None, None))).unwrap();
    let folder = doc.layers()[2];
    history.execute(&mut doc, Box::new(ReparentNode::new("", head, Some(folder), 0))).unwrap();
    let report = UkeyExporter::default().export(&doc, &path).unwrap();
    assert_eq!((report.created, report.updated), (1, 2));

    let json: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    let group = &json["rig"]["parts"][3]["value"];
    assert_eq!(group["name"], "Верх");
    assert!(group["sprite"].is_null());
    assert_eq!(group["children"], serde_json::json!([{ "idx": 2, "version": 1 }]));
    assert_eq!(json["rig"]["parts"][2]["value"]["parent"], serde_json::json!({ "idx": 3, "version": 1 }));
    let roots: Vec<u64> = json["rig"]["roots"].as_array().unwrap().iter().map(|r| r["idx"].as_u64().unwrap()).collect();
    assert_eq!(roots, vec![1, 3]);
    let moved = world_pos(&json, 2);
    assert!((moved[0] - head_world[0]).abs() < 1e-3 && (moved[1] - head_world[1]).abs() < 1e-3, "{moved:?}");
    format::validate(&serde_json::from_value::<Project>(json).unwrap()).unwrap();

    // Повторный экспорт находит часть папки по файлу компаньона и ничего не дублирует.
    let report = UkeyExporter::default().export(&doc, &path).unwrap();
    assert_eq!((report.created, report.updated), (0, 3));

    // Новый файл: папка идёт раньше своих слоёв, слой на том же месте в мире.
    let fresh = dir.path().join("fresh.ukey");
    UkeyExporter::default().export(&doc, &fresh).unwrap();
    let json: Value = serde_json::from_slice(&fs::read(&fresh).unwrap()).unwrap();
    assert!(json["rig"]["parts"][2]["value"]["sprite"].is_null());
    let world = world_pos(&json, 3);
    assert!((world[0] - head_world[0]).abs() < 1e-3 && (world[1] - head_world[1]).abs() < 1e-3, "{world:?}");

    // Слой вынули из папки: часть возвращается в корень на то же место.
    history.execute(&mut doc, Box::new(ReparentNode::new("", head, None, 1))).unwrap();
    UkeyExporter::default().export(&doc, &path).unwrap();
    let json: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    assert!(json["rig"]["parts"][2]["value"]["parent"].is_null());
    let back = world_pos(&json, 2);
    assert!((back[0] - head_world[0]).abs() < 1e-3 && (back[1] - head_world[1]).abs() < 1e-3, "{back:?}");
    format::validate(&serde_json::from_value::<Project>(json).unwrap()).unwrap();
}

/// Эффекты слоя и папки, в которой он лежит, запекаются в картинку слоя.
#[test]
fn layer_and_folder_effects_are_baked_into_sprite() {
    use kurbo::Shape;
    use ud_model::command::SetEffects;
    use ud_model::{Effect, EffectKind, Paint, Rgba};

    let mut doc = Document::new(Canvas { width: 40, height: 40, background: None, export_canvas: true });
    let mut history = History::default();
    let add = |doc: &mut Document, node: Node, parent| {
        let mut cmd = AddNode::new("", node, parent, None);
        ud_model::Command::apply(&mut cmd, doc).unwrap();
        cmd.created().unwrap()
    };
    let folder = add(&mut doc, Node::folder("Папка"), None);
    let layer = add(&mut doc, Node::layer("Слой"), Some(folder));
    let square = Geometry::Bezier(BezierPath::from_bezpath(&kurbo::Rect::new(5.0, 5.0, 35.0, 35.0).to_path(0.1)));
    let red = Style { fill: Some(Paint::Solid(Rgba::new(1.0, 0.0, 0.0, 1.0))), stroke: None, ..Style::default() };
    add(&mut doc, Node::shape("квадрат", square, red), Some(layer));

    let pixel = |doc: &Document| {
        let raster = ud_export::rasterize_layer(doc, layer).unwrap();
        let p = raster.pixmap.pixel(20, 20).unwrap();
        (p.red(), p.green(), p.blue())
    };
    assert_eq!(pixel(&doc), (255, 0, 0));

    // Тон слоя +120° — красный становится зелёным.
    let hue = |deg| Effect::new(EffectKind::HueSaturation { hue: deg, saturation: 0.0, lightness: 0.0 });
    history.execute(&mut doc, Box::new(SetEffects::new("", layer, vec![hue(120.0)]))).unwrap();
    assert_eq!(pixel(&doc), (0, 255, 0));
    // Папка добавляет ещё +120° поверх эффекта слоя — синий.
    history.execute(&mut doc, Box::new(SetEffects::new("", folder, vec![hue(120.0)]))).unwrap();
    assert_eq!(pixel(&doc), (0, 0, 255));
    // Выключенный эффект папки не действует.
    let mut off = hue(120.0);
    off.enabled = false;
    history.execute(&mut doc, Box::new(SetEffects::new("", folder, vec![off]))).unwrap();
    assert_eq!(pixel(&doc), (0, 255, 0));
}
