//! Экспорт картинок: объекты и слои — по границам рисунка, без учёта
//! рабочей области; рабочая область — целиком.

use kurbo::Shape;
use serde_json::Value;
use std::fs;
use ud_export::{ExportError, ImageOptions, ImageTarget, export_images, render_artboard, render_nodes};
use ud_model::command::AddNode;
use ud_model::{BezierPath, Canvas, Command, Document, Geometry, Node, NodeId, Paint, Rgba, Style};

fn add(doc: &mut Document, node: Node, parent: Option<NodeId>) -> NodeId {
    let mut cmd = AddNode::new("", node, parent, None);
    cmd.apply(doc).unwrap();
    cmd.created().unwrap()
}

fn rect(doc: &mut Document, layer: NodeId, name: &str, r: kurbo::Rect, color: Rgba) -> NodeId {
    let geom = Geometry::Bezier(BezierPath::from_bezpath(&r.to_path(0.1)));
    let style = Style { fill: Some(Paint::Solid(color)), stroke: None, ..Style::default() };
    add(doc, Node::shape(name, geom, style), Some(layer))
}

const RED: Rgba = Rgba { r: 1.0, g: 0.0, b: 0.0, a: 1.0 };
const BLUE: Rgba = Rgba { r: 0.0, g: 0.0, b: 1.0, a: 1.0 };

/// Холст 100×100; красный квадрат 10..30 внутри, синий 80..150 вылезает за край.
fn sample() -> (Document, NodeId, NodeId, NodeId) {
    let mut doc = Document::new(Canvas { width: 100, height: 100, background: Some(Rgba::WHITE), export_canvas: true });
    let layer = doc.layers()[0];
    let red = rect(&mut doc, layer, "Красный", kurbo::Rect::new(10.0, 10.0, 30.0, 30.0), RED);
    let blue = rect(&mut doc, layer, "Синий", kurbo::Rect::new(80.0, 80.0, 150.0, 150.0), BLUE);
    (doc, layer, red, blue)
}

fn png(path: &std::path::Path) -> image_size::Size {
    image_size::read(path)
}

/// Маленький разбор заголовка PNG без лишних зависимостей.
mod image_size {
    pub struct Size {
        pub w: u32,
        pub h: u32,
    }
    pub fn read(path: &std::path::Path) -> Size {
        let bytes = std::fs::read(path).unwrap();
        assert_eq!(&bytes[1..4], b"PNG");
        let be = |i: usize| u32::from_be_bytes(bytes[i..i + 4].try_into().unwrap());
        Size { w: be(16), h: be(20) }
    }
}

#[test]
fn object_is_cropped_to_its_bounds() {
    let (doc, _, red, _) = sample();
    let image = render_nodes(&doc, &[red], &ImageOptions::default()).unwrap().unwrap();
    assert_eq!(image.size(), [20, 20]);
    assert_eq!(image.offset, [10, 10]);
    let p = image.pixmap.pixel(10, 10).unwrap();
    assert_eq!((p.red(), p.green(), p.blue(), p.alpha()), (255, 0, 0, 255));
}

#[test]
fn object_outside_canvas_is_not_clipped() {
    let (doc, _, _, blue) = sample();
    let image = render_nodes(&doc, &[blue], &ImageOptions::default()).unwrap().unwrap();
    assert_eq!(image.size(), [70, 70]);
    assert_eq!(image.offset, [80, 80]);
}

#[test]
fn scale_and_padding_apply_to_objects() {
    let (doc, _, red, _) = sample();
    let opts = ImageOptions { scale: 2.0, padding: 5, ..ImageOptions::default() };
    let image = render_nodes(&doc, &[red], &opts).unwrap().unwrap();
    assert_eq!(image.size(), [50, 50]);
    assert_eq!(image.offset, [15, 15]);
    assert_eq!(image.pixmap.pixel(2, 2).unwrap().alpha(), 0);
}

#[test]
fn several_objects_one_image_or_separate_files() {
    let (doc, _, red, blue) = sample();
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("оба.png");
    let target = ImageTarget::Nodes { ids: vec![blue, red], separate: false };
    export_images(&doc, &target, &ImageOptions::default(), &file).unwrap();
    let size = png(&file);
    assert_eq!((size.w, size.h), (140, 140));

    let out = dir.path().join("по-отдельности");
    let target = ImageTarget::Nodes { ids: vec![blue, red], separate: true };
    let report = export_images(&doc, &target, &ImageOptions::default(), &out).unwrap();
    assert_eq!(report.files.len(), 2);
    assert_eq!(png(&out.join("красный.png")).w, 20);
    assert_eq!(png(&out.join("синий.png")).w, 70);
}

#[test]
fn layer_from_panel_exports_all_its_objects() {
    let (doc, layer, _, _) = sample();
    let image = render_nodes(&doc, &[layer], &ImageOptions::default()).unwrap().unwrap();
    assert_eq!(image.size(), [140, 140]);
    assert_eq!(image.offset, [10, 10]);
}

#[test]
fn artboard_is_canvas_sized_with_background() {
    let (doc, _, _, _) = sample();
    let image = render_artboard(&doc, &ImageOptions { background: true, ..ImageOptions::default() }).unwrap();
    assert_eq!(image.size(), [100, 100]);
    let corner = image.pixmap.pixel(0, 0).unwrap();
    assert_eq!((corner.red(), corner.green(), corner.blue(), corner.alpha()), (255, 255, 255, 255));
    let no_bg =
        render_artboard(&doc, &ImageOptions { background: false, scale: 0.5, ..ImageOptions::default() }).unwrap();
    assert_eq!(no_bg.size(), [50, 50]);
    assert_eq!(no_bg.pixmap.pixel(0, 0).unwrap().alpha(), 0);
}

#[test]
fn artboard_skips_reference_layers() {
    let mut doc = Document::new(Canvas { width: 50, height: 50, background: None, export_canvas: true });
    let layer = add(&mut doc, Node::reference("Референс"), None);
    rect(&mut doc, layer, "фон", kurbo::Rect::new(0.0, 0.0, 50.0, 50.0), RED);
    let image = render_artboard(&doc, &ImageOptions::default()).unwrap();
    assert_eq!(image.pixmap.pixel(25, 25).unwrap().alpha(), 0);
}

#[test]
fn layers_are_cropped_and_hidden_or_empty_skipped() {
    let (mut doc, _, _, _) = sample();
    let empty = add(&mut doc, Node::layer("Пустой"), None);
    let hidden = add(&mut doc, Node::layer("Скрытый"), None);
    rect(&mut doc, hidden, "x", kurbo::Rect::new(0.0, 0.0, 5.0, 5.0), RED);
    doc.set_visible(hidden, false).unwrap();
    let _ = empty;

    let dir = tempfile::tempdir().unwrap();
    let report = export_images(&doc, &ImageTarget::Layers, &ImageOptions::default(), dir.path()).unwrap();
    // Один слой с рисунком и манифест; пустой — предупреждение, скрытый не экспортируется.
    assert_eq!(report.files.len(), 2);
    assert_eq!(report.warnings.len(), 1);
    let manifest: Value = serde_json::from_slice(&fs::read(dir.path().join("layers.json")).unwrap()).unwrap();
    let layer = &manifest["layers"][0];
    assert_eq!(layer["offset"], serde_json::json!([10, 10]));
    assert_eq!(layer["size"], serde_json::json!([140, 140]));
    assert_eq!(png(&dir.path().join(layer["file"].as_str().unwrap())).w, 140);

    // Все слои размером с рабочую область, скрытые тоже.
    let all = ImageOptions { crop: true, visible_only: false, ..ImageOptions::default() };
    let dir = tempfile::tempdir().unwrap();
    let report = export_images(&doc, &ImageTarget::Layers, &all, dir.path()).unwrap();
    assert_eq!(report.files.len(), 4);
    assert_eq!(png(&dir.path().join("02_скрытый.png")).w, 100);
}

#[test]
fn layer_opacity_is_baked_into_object_image() {
    let (mut doc, layer, red, _) = sample();
    let mut props = doc.node(layer).unwrap().props();
    props.opacity = 0.5;
    let mut cmd = ud_model::command::SetNodeProps::new(layer, props);
    cmd.apply(&mut doc).unwrap();
    let image = render_nodes(&doc, &[red], &ImageOptions::default()).unwrap().unwrap();
    let a = image.pixmap.pixel(10, 10).unwrap().alpha();
    assert!((126..=129).contains(&a), "{a}");
}

#[test]
fn hidden_object_chosen_explicitly_is_exported() {
    let (mut doc, _, red, _) = sample();
    doc.set_visible(red, false).unwrap();
    let image = render_nodes(&doc, &[red], &ImageOptions::default()).unwrap().unwrap();
    assert_eq!(image.size(), [20, 20]);
}

#[test]
fn empty_layer_is_nothing_to_export() {
    let (mut doc, _, _, _) = sample();
    let empty = add(&mut doc, Node::layer("Пустой"), None);
    let dir = tempfile::tempdir().unwrap();
    let target = ImageTarget::Nodes { ids: vec![empty], separate: false };
    let err = export_images(&doc, &target, &ImageOptions::default(), &dir.path().join("a.png")).unwrap_err();
    assert!(matches!(err, ExportError::Empty));
}

#[test]
fn plan_matches_export_and_preview_shrinks() {
    let (doc, _, red, blue) = sample();
    let opts = ImageOptions { padding: 4, ..ImageOptions::default() };
    let target = ImageTarget::Nodes { ids: vec![red, blue], separate: true };
    let full = ud_export::plan(&doc, &target, &opts, 1.0).unwrap();
    let names: Vec<&str> = full.images.iter().map(|p| p.file.as_str()).collect();
    assert_eq!(names.len(), 2);
    let dir = std::env::temp_dir().join("ud_plan_test");
    let _ = fs::remove_dir_all(&dir);
    export_images(&doc, &target, &opts, &dir).unwrap();
    for planned in &full.images {
        let size = png(&dir.join(&planned.file));
        assert_eq!([size.w, size.h], planned.image.size());
    }
    // предпросмотр вдвое меньше: и рисунок, и поля
    let half = ud_export::plan(&doc, &target, &opts, 0.5).unwrap();
    let [w, h] = full.images[0].image.size();
    let [hw, hh] = half.images[0].image.size();
    assert!(hw.abs_diff(w / 2) <= 2 && hh.abs_diff(h / 2) <= 2, "{w}×{h} → {hw}×{hh}");
    let art = ud_export::plan(&doc, &ImageTarget::Artboard, &opts, 0.5).unwrap();
    assert_eq!(art.images[0].image.size(), [50, 50]);
}

#[test]
fn artboard_without_export_canvas_is_trimmed_over_background() {
    let (mut doc, ..) = sample();
    doc.canvas.export_canvas = false;
    let image = render_artboard(&doc, &ImageOptions { background: true, ..ImageOptions::default() }).unwrap();
    // от красного 10..30 до синего 80..150, за краем холста — тоже
    assert_eq!(image.size(), [140, 140]);
    // пустой угол между квадратами залит фоном холста
    let p = image.pixmap.pixel(0, 139).unwrap();
    assert_eq!((p.red(), p.green(), p.blue(), p.alpha()), (255, 255, 255, 255));
    let p = image.pixmap.pixel(5, 5).unwrap();
    assert_eq!((p.red(), p.green(), p.blue(), p.alpha()), (255, 0, 0, 255));
}

#[test]
fn selection_is_cropped_to_canvas_with_background() {
    let (doc, _, red, blue) = sample();
    let at = |image: &ud_export::image::RasterImage, x, y| {
        let p = image.pixmap.pixel(x, y).unwrap();
        (p.red(), p.green(), p.blue(), p.alpha())
    };
    let opts = ImageOptions { crop: true, background: true, ..ImageOptions::default() };
    let image = render_nodes(&doc, &[blue], &opts).unwrap().unwrap();
    // размером с холст, на своём месте, без остальных объектов
    assert_eq!((image.size(), image.offset), ([100, 100], [0, 0]));
    assert_eq!(at(&image, 90, 90), (0, 0, 255, 255));
    assert_eq!(at(&image, 15, 15), (255, 255, 255, 255));
    // только фон: по границам рисунка, поля тоже залиты
    let opts = ImageOptions { background: true, padding: 5, ..ImageOptions::default() };
    let image = render_nodes(&doc, &[red], &opts).unwrap().unwrap();
    assert_eq!(image.size(), [30, 30]);
    assert_eq!(at(&image, 0, 0), (255, 255, 255, 255));
    assert_eq!(at(&image, 5, 5), (255, 0, 0, 255));
}

#[test]
fn formats_jpeg_webp_svg() {
    let (doc, _, red, blue) = sample();
    let dir = tempfile::tempdir().unwrap();
    let target = ImageTarget::Nodes { ids: vec![red, blue], separate: false };
    for (format, magic) in [
        (ud_export::FileFormat::Jpeg, &b"\xFF\xD8\xFF"[..]),
        (ud_export::FileFormat::Webp, &b"RIFF"[..]),
        (ud_export::FileFormat::Svg, &b"<?xml"[..]),
    ] {
        let file = dir.path().join(format!("both.{}", format.ext()));
        let opts = ImageOptions { format, ..ImageOptions::default() };
        export_images(&doc, &target, &opts, &file).unwrap();
        let bytes = fs::read(&file).unwrap();
        assert!(bytes.starts_with(magic), "{format:?}");
    }
    // SVG: оба квадрата контурами, область — от красного до синего, в координатах документа
    let svg = fs::read_to_string(dir.path().join("both.svg")).unwrap();
    assert_eq!(svg.matches("<path").count(), 2, "{svg}");
    assert!(svg.contains("fill=\"#ff0000\"") && svg.contains("fill=\"#0000ff\""), "{svg}");
    assert!(svg.contains("width=\"140\" height=\"140\" viewBox=\"10 10 140 140\""), "{svg}");
}
