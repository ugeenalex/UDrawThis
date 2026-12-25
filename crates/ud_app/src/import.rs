//! Импорт файлов (общий с UKeyAnimate разбор — `uare_ui::import`): растровые картинки
//! и PSD становятся слоями с картинками, SVG — слоем с векторными фигурами.
//!
//! Каждый файл — одна команда истории (`AddNode::tree`): отменяется целиком.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, TryRecvError, channel};

use crate::app::UDrawApp;
use crate::i18n::{tf, tr};
use crate::library::fresh;
use eframe::egui;
use uare_ui::image::RgbaImage;
use uare_ui::import::{self, ImportError, Imported};
use ud_model::command::AddNode;
use ud_model::kurbo::{Affine, BezPath, PathEl, Point, Rect};
use ud_model::{
    BezierPath, BrushDef, BrushKind, FillRule, Geometry, Gradient, GradientKind, GradientStop, ImageAsset, ImageId,
    LineCap, LineJoin, Node, NodeTree, Paint, Primitive, Rgba, StrokeStyle, Style, Texture, TextureFlow,
};

/// Кисть набора Photoshop, готовая для библиотеки: картинка, интервал, поворот по линии, папка.
#[derive(Debug)]
pub struct AbrTip {
    asset: ImageAsset,
    spacing: f32,
    rotate: bool,
    folder: String,
}

/// Итог чтения наборов: кисти, сколько пропущено и ошибки файлов.
pub type AbrResult = (Vec<AbrTip>, usize, Vec<String>);
/// Чтение наборов в фоне: в большом — сотни отпечатков.
pub type AbrImport = Receiver<AbrResult>;

fn read_abr(paths: &[PathBuf]) -> AbrResult {
    let (mut tips, mut skipped, mut errors) = (Vec::new(), 0, Vec::new());
    for path in paths {
        let stem = path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
        let read = std::fs::read(path).map_err(|e| e.to_string());
        let abr = match read.and_then(|b| ud_io::abr::read(&b, &stem).map_err(|e| tr(e.message()).to_owned())) {
            Ok(abr) => abr,
            Err(err) => {
                errors.push(format!("{stem}: {err}"));
                continue;
            }
        };
        skipped += abr.skipped;
        for b in abr.brushes {
            match ud_io::mask_image(&b.name, b.width, b.height, &b.mask, crate::images::STAMP_MAX_SIDE) {
                Ok(asset) => tips.push(AbrTip {
                    asset,
                    spacing: b.spacing.clamp(0.05, 4.0),
                    rotate: b.follows_path,
                    folder: b.folder.unwrap_or_else(|| stem.clone()),
                }),
                Err(_) => skipped += 1,
            }
        }
    }
    (tips, skipped, errors)
}

impl UDrawApp {
    /// Наборы кистей Photoshop — в библиотеку, папками по именам наборов.
    pub(crate) fn import_abr(&mut self, paths: Vec<PathBuf>) {
        if paths.is_empty() || self.abr_import.is_some() {
            return;
        }
        let (send, receive) = channel();
        self.abr_import = Some(receive);
        self.info(tr("Читаю кисти…"));
        std::thread::spawn(move || {
            let _ = send.send(read_abr(&paths));
        });
    }

    /// Каждый кадр: прочитанные наборы ложатся в библиотеку одним шагом.
    pub(crate) fn tick_abr(&mut self, ctx: &egui::Context) {
        let Some(import) = &self.abr_import else { return };
        let (tips, skipped, errors) = match import.try_recv() {
            Ok(done) if !self.library.is_loading() => done,
            Err(TryRecvError::Disconnected) => {
                self.abr_import = None;
                return;
            }
            _ => {
                ctx.request_repaint_after(std::time::Duration::from_millis(100));
                return;
            }
        };
        self.abr_import = None;
        let count = tips.len();
        let defs = tips
            .into_iter()
            .map(|tip| {
                let name = tip.asset.name.clone();
                let image = self.library.add_image(tip.asset);
                let kind = BrushKind::Stamp {
                    image,
                    flow: TextureFlow::Stamps,
                    spacing: tip.spacing,
                    rotate: tip.rotate,
                    tint: true,
                };
                (fresh(BrushDef::new(name, kind)), Some(tip.folder))
            })
            .collect::<Vec<_>>();
        if !defs.is_empty() {
            crate::brushes::insert(self, defs, "кисти Photoshop", ud_tools::next_group());
        }
        match errors.first() {
            Some(err) => self.error(tf("Не удалось прочитать кисти {}", &[err])),
            None if skipped > 0 => {
                self.info(tf("Добавлено кистей: {}, без отпечатка пропущено: {}", &[&count, &skipped]));
            }
            None => self.info(tf("Добавлено кистей: {}", &[&count])),
        }
    }

    /// «Файл → Импорт…»: диалог с картинками, PSD и SVG (несколько файлов).
    pub(crate) fn pick_import(&mut self) {
        let dialog = rfd::FileDialog::new().add_filter(tr("Картинки, PSD, SVG"), import::EXTENSIONS);
        self.jobs.ask("Импортирую…", dialog, rfd::FileDialog::pick_files, |paths| {
            let files = read_files(paths);
            Box::new(move |app, _| app.insert_files(files))
        });
    }

    /// Файлы, брошенные на окно: рисунки открываются вкладками, картинки, PSD и SVG —
    /// импортируются в текущий документ.
    pub(crate) fn handle_drop(&mut self, ctx: &egui::Context) {
        import::drop_overlay(ctx, tr("Отпустите, чтобы импортировать"));
        let (docs, files) = dropped(ctx);
        let abr = ctx.input(|i| {
            let paths = i.raw.dropped_files.iter().map(|f| f.path().to_path_buf());
            paths.filter(|p| import::extension(p).as_deref() == Some("abr")).collect::<Vec<_>>()
        });
        self.import_abr(abr);
        // открыт вопрос о несохранённом или диалог: они про текущую вкладку, менять её нельзя
        if self.pending.is_some() || self.jobs.busy() {
            return;
        }
        if !docs.is_empty() {
            self.jobs.run("Открываю…", move || {
                let (docs, files) = (crate::file_actions::read_docs(docs), read_files(files));
                Box::new(move |app, _| {
                    app.open_read(docs);
                    if !files.is_empty() {
                        app.insert_files(files);
                    }
                })
            });
        } else if !files.is_empty() {
            if self.start.is_some() {
                self.error(tr("Создайте или откройте рисунок, чтобы импортировать файлы"));
            } else {
                self.jobs.run("Импортирую…", move || {
                    let files = read_files(files);
                    Box::new(move |app, _| app.insert_files(files))
                });
            }
        }
    }

    /// Прочитанные файлы — новыми слоями поверх остальных; итог — в строке состояния.
    fn insert_files(&mut self, files: Vec<(PathBuf, Result<Prepared, ImportError>)>) {
        let mut added = Vec::new();
        let mut failed: Option<(PathBuf, ImportError)> = None;
        for (path, prepared) in files {
            match prepared {
                Ok(prepared) => {
                    let tree = self.prepared_tree(prepared);
                    let before = self.doc.doc.layers().to_vec();
                    self.execute_all(vec![Box::new(AddNode::tree("импорт", tree, None, None))], None);
                    added.extend(self.doc.doc.layers().iter().copied().filter(|id| !before.contains(id)));
                }
                Err(e) => failed = failed.or(Some((path, e))),
            }
        }
        match failed {
            Some((path, e)) => {
                let name = path.file_name().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
                self.error(tf("Не удалось импортировать {}: {}", &[&name, &tr(e.message())]));
            }
            None => self.info(tf("Импортировано слоёв: {}", &[&added.len()])),
        }
        if let Some(&last) = added.last() {
            self.active_layer = Some(last);
        }
    }

    /// Картинка из буфера обмена (Ctrl+V) — новым слоем «Вставка» по центру холста.
    pub(crate) fn import_pasted(&mut self, image: &RgbaImage) {
        let name = tr("Вставка");
        match picture_asset(name, image, None) {
            Ok(asset) => {
                let id = self.doc.doc.add_image(asset);
                let layer = self.picture_layer(name, id, image.dimensions());
                let before = self.doc.doc.layers().to_vec();
                self.execute_all(vec![Box::new(AddNode::tree("вставка картинки", layer, None, None))], None);
                if let Some(&new) = self.doc.doc.layers().iter().find(|id| !before.contains(id)) {
                    self.active_layer = Some(new);
                }
                self.info(tr("Картинка вставлена новым слоем"));
            }
            Err(e) => self.error(tf("Не удалось вставить картинку: {}", &[&tr(e.message())])),
        }
    }

    /// Дерево узлов для вставки; картинки добавляются в документ.
    fn prepared_tree(&mut self, prepared: Prepared) -> NodeTree {
        match prepared {
            Prepared::Picture { name, asset, size } => {
                let id = self.doc.doc.add_image(asset);
                self.picture_layer(&name, id, size)
            }
            Prepared::Layered { name, groups, layers } => self.psd_tree(&name, &groups, layers),
            Prepared::Vector { name, shapes } => {
                let mut layer = NodeTree::leaf(Node::layer(self.doc.doc.unique_layer_name(&name)));
                layer.children = shapes;
                layer
            }
        }
    }

    /// Слой с одной картинкой, вписанной в холст по центру (как «Добавить картинку»).
    fn picture_layer(&self, name: &str, image: ImageId, size: (u32, u32)) -> NodeTree {
        let doc = &self.doc.doc;
        let mut layer = NodeTree::leaf(Node::layer(doc.unique_layer_name(name)));
        let picture = crate::images::picture_node(image, name.to_owned(), size, doc.canvas.width, doc.canvas.height);
        layer.children.push(NodeTree::leaf(picture));
        layer
    }

    /// PSD: папка с именем файла, внутри — папки групп и слои с картинками на своих местах
    /// (левый верхний угол PSD — угол холста), снизу вверх.
    fn psd_tree(&mut self, stem: &str, groups: &[import::Group], layers: Vec<PsdLayer>) -> NodeTree {
        let mut root = NodeTree::leaf(Node::folder(self.doc.doc.unique_layer_name(stem)));
        // путь папок до каждого слоя: группы PSD создаются, когда встречается их нижний слой
        let groups: HashMap<u32, &import::Group> = groups.iter().map(|g| (g.id, g)).collect();
        let mut open = Vec::new();
        for layer in layers {
            let (w, h) = layer.size;
            let stored = layer.asset.size();
            let id = self.doc.doc.add_image(layer.asset);
            let scale = f64::from(w) / f64::from(stored.0.max(1));
            let origin = Point::new(f64::from(layer.left), f64::from(layer.top));
            let rect = Rect::from_origin_size(origin, (f64::from(w), f64::from(h)));
            let style =
                Style { fill: Some(Paint::Texture(Texture::at(id, origin, scale))), stroke: None, ..Style::default() };
            let picture = Node::shape(layer.name.clone(), Geometry::Primitive(Primitive::rect(rect)), style);
            let mut node = Node::layer(layer.name.clone());
            node.visible = layer.visible;
            node.opacity = f32::from(layer.opacity) / 255.0;
            let mut tree = NodeTree::leaf(node);
            tree.children.push(NodeTree::leaf(picture));
            // цепочка групп от внешней к слою
            let mut chain = Vec::new();
            let mut g = layer.group;
            while let Some(id) = g.filter(|_| chain.len() < 64) {
                chain.push(id);
                g = groups.get(&id).and_then(|g| g.parent);
            }
            chain.reverse();
            folder_at(&mut root, &chain, &mut open, &groups).children.push(tree);
        }
        root
    }
}

/// Файл, разобранный для вставки: распаковка и сжатие картинок — в фоновом потоке.
enum Prepared {
    /// `size` — исходный размер: хранимая картинка может быть уменьшена.
    Picture {
        name: String,
        asset: ImageAsset,
        size: (u32, u32),
    },
    Layered {
        name: String,
        groups: Vec<import::Group>,
        layers: Vec<PsdLayer>,
    },
    Vector {
        name: String,
        shapes: Vec<NodeTree>,
    },
}

/// Слой PSD с готовой картинкой.
struct PsdLayer {
    name: String,
    asset: ImageAsset,
    size: (u32, u32),
    left: i32,
    top: i32,
    visible: bool,
    opacity: u8,
    group: Option<u32>,
}

fn read_files(paths: Vec<PathBuf>) -> Vec<(PathBuf, Result<Prepared, ImportError>)> {
    paths
        .into_iter()
        .map(|path| {
            let prepared = read_file(&path);
            (path, prepared)
        })
        .collect()
}

fn read_file(path: &Path) -> Result<Prepared, ImportError> {
    let name = path.file_stem().map_or_else(|| tr("Картинка").to_owned(), |s| s.to_string_lossy().into_owned());
    match import::load(path)? {
        Imported::Raster(image) => {
            // PNG и JPEG храним как есть, остальное — PNG
            let raw = matches!(import::extension(path).as_deref(), Some("png" | "jpg" | "jpeg"));
            let bytes = if raw { std::fs::read(path).ok() } else { None };
            Ok(Prepared::Picture { asset: picture_asset(&name, &image, bytes)?, size: image.dimensions(), name })
        }
        Imported::Layered(doc) => {
            let layer = |l: import::Layer| {
                Ok(PsdLayer {
                    asset: picture_asset(&l.name, &l.image, None)?,
                    size: l.image.dimensions(),
                    name: l.name,
                    left: l.left,
                    top: l.top,
                    visible: l.visible,
                    opacity: l.opacity,
                    group: l.group,
                })
            };
            let layers = doc.layers.into_iter().map(layer).collect::<Result<_, ImportError>>()?;
            Ok(Prepared::Layered { name, groups: doc.groups, layers })
        }
        Imported::Svg(data) => {
            let mut shapes = Vec::new();
            svg_group(import::parse_svg(&data)?.root(), 1.0, &mut shapes);
            Ok(Prepared::Vector { name, shapes })
        }
    }
}

/// Картинка документа. `encoded` — исходные байты PNG/JPEG, иначе кодируем в PNG.
fn picture_asset(name: &str, image: &RgbaImage, encoded: Option<Vec<u8>>) -> Result<ImageAsset, ImportError> {
    let bytes = match encoded {
        Some(b) => b,
        None => {
            let mut png = std::io::Cursor::new(Vec::new());
            image
                .write_to(&mut png, uare_ui::image::ImageFormat::Png)
                .map_err(|e| ImportError::Decode(e.to_string()))?;
            png.into_inner()
        }
    };
    ud_io::decode_image(name, bytes, ud_io::MAX_IMAGE_SIDE).map_err(|e| ImportError::Decode(e.to_string()))
}

/// Папка для цепочки групп PSD `chain` внутри `root`. Слои группы в PSD идут подряд,
/// поэтому открытые папки (`open` — цепочка прошлого слоя) всегда последние дети своего
/// уровня: общую часть цепочки проходим по ним, недостающие папки создаём в конце.
fn folder_at<'a>(
    root: &'a mut NodeTree,
    chain: &[u32],
    open: &mut Vec<u32>,
    groups: &HashMap<u32, &import::Group>,
) -> &'a mut NodeTree {
    let common = chain.iter().zip(open.iter()).take_while(|(a, b)| a == b).count();
    let mut node = root;
    for _ in 0..common {
        node = node.children.last_mut().expect("open folder is the last child");
    }
    for id in &chain[common..] {
        let mut folder = Node::folder(groups.get(id).map_or_else(String::new, |g| g.name.clone()));
        folder.visible = groups.get(id).is_none_or(|g| g.visible);
        node.children.push(NodeTree::leaf(folder));
        node = node.children.last_mut().expect("just pushed");
    }
    *open = chain.to_vec();
    node
}

// ---- SVG → фигуры ----

fn svg_group(group: &resvg_usvg::Group, opacity: f32, out: &mut Vec<NodeTree>) {
    for node in group.children() {
        match node {
            resvg_usvg::Node::Group(g) => svg_group(g, opacity * g.opacity().get(), out),
            resvg_usvg::Node::Path(p) if p.is_visible() => {
                if let Some(n) = svg_path(p, opacity) {
                    out.push(NodeTree::leaf(n));
                }
            }
            // текст уже переведён в кривые
            resvg_usvg::Node::Text(t) => svg_group(t.flattened(), opacity, out),
            resvg_usvg::Node::Path(_) | resvg_usvg::Node::Image(_) => {}
        }
    }
}

use uare_ui::import::resvg::usvg as resvg_usvg;

fn affine(t: resvg_usvg::Transform) -> Affine {
    Affine::new([f64::from(t.sx), f64::from(t.ky), f64::from(t.kx), f64::from(t.sy), f64::from(t.tx), f64::from(t.ty)])
}

fn svg_path(path: &resvg_usvg::Path, opacity: f32) -> Option<Node> {
    let ts = affine(path.abs_transform());
    let mut bez = BezPath::new();
    let p = |x: f32, y: f32| ts * Point::new(f64::from(x), f64::from(y));
    for seg in path.data().segments() {
        use uare_ui::import::resvg::tiny_skia::PathSegment as S;
        match seg {
            S::MoveTo(a) => bez.move_to(p(a.x, a.y)),
            S::LineTo(a) => bez.line_to(p(a.x, a.y)),
            S::QuadTo(a, b) => bez.quad_to(p(a.x, a.y), p(b.x, b.y)),
            S::CubicTo(a, b, c) => bez.curve_to(p(a.x, a.y), p(b.x, b.y), p(c.x, c.y)),
            S::Close => bez.close_path(),
        }
    }
    let subpaths = split(&bez);
    if subpaths.is_empty() {
        return None;
    }
    let geometry = if subpaths.len() == 1 {
        Geometry::Bezier(BezierPath::from_bezpath(&subpaths[0]))
    } else {
        Geometry::Compound(subpaths.iter().map(BezierPath::from_bezpath).collect())
    };
    let fill = path.fill().and_then(|f| paint(f.paint(), opacity * f.opacity().get(), path.abs_transform()));
    let fill_rule = match path.fill().map(resvg_usvg::Fill::rule) {
        Some(resvg_usvg::FillRule::EvenOdd) => FillRule::EvenOdd,
        _ => FillRule::NonZero,
    };
    let stroke = path.stroke().and_then(|s| {
        let paint = paint(s.paint(), opacity * s.opacity().get(), path.abs_transform())?;
        Some(StrokeStyle {
            paint,
            width: f64::from(s.width().get()) * ts.determinant().abs().sqrt(),
            cap: match s.linecap() {
                resvg_usvg::LineCap::Butt => LineCap::Butt,
                resvg_usvg::LineCap::Round => LineCap::Round,
                resvg_usvg::LineCap::Square => LineCap::Square,
            },
            join: match s.linejoin() {
                resvg_usvg::LineJoin::Round => LineJoin::Round,
                resvg_usvg::LineJoin::Bevel => LineJoin::Bevel,
                _ => LineJoin::Miter,
            },
            brush: None,
            align: ud_model::StrokeAlign::Center,
        })
    });
    if fill.is_none() && stroke.is_none() {
        return None;
    }
    let name = if path.id().is_empty() { tr("Фигура").to_owned() } else { path.id().to_owned() };
    Some(Node::shape(name, geometry, Style { fill, fill_rule, stroke }))
}

/// Подпути кривой по `MoveTo`.
fn split(path: &BezPath) -> Vec<BezPath> {
    let mut out: Vec<BezPath> = Vec::new();
    for el in path.elements() {
        if matches!(el, PathEl::MoveTo(_)) || out.is_empty() {
            out.push(BezPath::new());
        }
        if let Some(last) = out.last_mut() {
            last.push(*el);
        }
    }
    out.retain(|p| p.elements().len() > 1);
    out
}

fn color(c: resvg_usvg::Color, alpha: f32) -> Rgba {
    Rgba::from_rgba8([c.red, c.green, c.blue, 255]).with_alpha_factor(alpha)
}

/// Краска SVG: цвет и градиенты; узоры (pattern) пропускаются.
fn paint(paint: &resvg_usvg::Paint, opacity: f32, abs: resvg_usvg::Transform) -> Option<Paint> {
    let stops = |base: &[resvg_usvg::Stop]| -> Vec<GradientStop> {
        base.iter()
            .map(|s| GradientStop { offset: s.offset().get(), color: color(s.color(), s.opacity().get() * opacity) })
            .collect()
    };
    let gradient = |kind, stops: Vec<GradientStop>, a: Point, b: Point, t: resvg_usvg::Transform| {
        let ts = affine(abs) * affine(t);
        (stops.len() >= 2).then(|| Paint::Gradient(Gradient { kind, stops, start: ts * a, end: ts * b }))
    };
    match paint {
        resvg_usvg::Paint::Color(c) => Some(Paint::Solid(color(*c, opacity))),
        resvg_usvg::Paint::LinearGradient(g) => gradient(
            GradientKind::Linear,
            stops(g.stops()),
            Point::new(f64::from(g.x1()), f64::from(g.y1())),
            Point::new(f64::from(g.x2()), f64::from(g.y2())),
            g.transform(),
        ),
        resvg_usvg::Paint::RadialGradient(g) => gradient(
            GradientKind::Radial,
            stops(g.stops()),
            Point::new(f64::from(g.cx()), f64::from(g.cy())),
            Point::new(f64::from(g.cx() + g.r().get()), f64::from(g.cy())),
            g.transform(),
        ),
        resvg_usvg::Paint::Pattern(_) => None,
    }
}

/// Перетаскивание файлов на окно: `.udraw` открываются, остальное импортируется.
pub(crate) fn dropped(ctx: &egui::Context) -> (Vec<PathBuf>, Vec<PathBuf>) {
    let all: Vec<PathBuf> = ctx.input(|i| i.raw.dropped_files.iter().map(|f| f.path().to_path_buf()).collect());
    let (docs, rest): (Vec<PathBuf>, Vec<PathBuf>) =
        all.into_iter().partition(|p| import::extension(p).as_deref() == Some(ud_io::EXTENSION));
    (docs, rest.into_iter().filter(|p| import::is_supported(p)).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shapes(svg: &[u8]) -> Vec<Node> {
        let tree = import::parse_svg(svg).unwrap();
        let mut out = Vec::new();
        svg_group(tree.root(), 1.0, &mut out);
        out.into_iter().map(|t| t.node).collect()
    }

    #[test]
    fn svg_paths_become_shapes_in_document_space() {
        let svg = br##"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="100">
            <g transform="translate(10 20)" opacity="0.5">
              <rect id="box" width="30" height="10" fill="#ff0000" stroke="#0000ff" stroke-width="2"/>
            </g>
            <path d="M0 0 H10 V10 Z M20 20 H30 V30 Z" fill-rule="evenodd" fill="#00ff00"/>
            <circle cx="50" cy="50" r="5" fill="none"/>
          </svg>"##;
        let nodes = shapes(svg);
        // круг без заливки и обводки пропущен
        assert_eq!(nodes.len(), 2);
        let ud_model::NodeKind::Shape { geometry, style } = &nodes[0].kind else { panic!("shape") };
        assert_eq!(nodes[0].name, "box");
        let bounds = ud_model::kurbo::Shape::bounding_box(&geometry.to_bezpath());
        assert_eq!((bounds.x0, bounds.y0, bounds.x1, bounds.y1), (10.0, 20.0, 40.0, 30.0));
        let Some(Paint::Solid(fill)) = &style.fill else { panic!("solid fill") };
        assert_eq!(fill.to_rgba8(), [255, 0, 0, 128]);
        assert_eq!(style.stroke.as_ref().map(|s| s.width), Some(2.0));
        let ud_model::NodeKind::Shape { geometry, style } = &nodes[1].kind else { panic!("shape") };
        assert!(matches!(geometry, Geometry::Compound(parts) if parts.len() == 2));
        assert_eq!(style.fill_rule, FillRule::EvenOdd);
    }

    #[test]
    fn svg_gradient_keeps_axis() {
        let svg = br##"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="100">
            <defs><linearGradient id="g" x1="0" y1="0" x2="100" y2="0" gradientUnits="userSpaceOnUse">
              <stop offset="0" stop-color="#000"/><stop offset="1" stop-color="#fff"/></linearGradient></defs>
            <rect width="100" height="10" fill="url(#g)"/></svg>"##;
        let nodes = shapes(svg);
        let ud_model::NodeKind::Shape { style, .. } = &nodes[0].kind else { panic!("shape") };
        let Some(Paint::Gradient(g)) = &style.fill else { panic!("gradient") };
        assert_eq!((g.start, g.end), (Point::new(0.0, 0.0), Point::new(100.0, 0.0)));
        assert_eq!(g.stops.len(), 2);
    }

    #[test]
    fn psd_groups_nest_in_order() {
        let g = |id, parent| import::Group { id, name: format!("g{id}"), parent, visible: true };
        let (a, b) = (g(1, None), g(2, Some(1)));
        let groups: HashMap<u32, &import::Group> = [(1, &a), (2, &b)].into_iter().collect();
        let mut root = NodeTree::leaf(Node::folder("psd"));
        let mut open = Vec::new();
        let leaf = |n: &str| NodeTree::leaf(Node::layer(n));
        folder_at(&mut root, &[], &mut open, &groups).children.push(leaf("bottom"));
        folder_at(&mut root, &[1, 2], &mut open, &groups).children.push(leaf("deep"));
        folder_at(&mut root, &[1], &mut open, &groups).children.push(leaf("mid"));
        folder_at(&mut root, &[], &mut open, &groups).children.push(leaf("top"));
        let names = |t: &NodeTree| t.children.iter().map(|c| c.node.name.clone()).collect::<Vec<_>>();
        assert_eq!(names(&root), ["bottom", "g1", "top"]);
        assert_eq!(names(&root.children[1]), ["g2", "mid"]);
        assert_eq!(names(&root.children[1].children[0]), ["deep"]);
    }
}
