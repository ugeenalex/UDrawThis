//! Экспорт картинок PNG — единый модуль с тремя целями ([`ImageTarget`]):
//! вся рабочая область одним изображением, слои по отдельности и выбранные
//! объекты. Слои и объекты обрезаются по своему рисунку и не зависят от
//! размера рабочей области: то, что вылезло за край холста, тоже попадает
//! в картинку. Картинки выглядят как на холсте: прозрачность и эффекты узла
//! и слоёв/папок, в которых он лежит, уже применены к пикселям.

use crate::raster::{MAX_SIDE, alpha_bounds};
use crate::slug::slug;
use crate::{ExportError, ExportReport, write_atomic};
use kurbo::Affine;
use serde::Serialize;
use std::collections::HashSet;
use std::fs;
use std::ops::RangeInclusive;
use std::path::Path;
use ud_model::{BlendMode, Document, NodeId};
use ud_render_cpu::render_to_pixmap;
use ud_render_cpu::tiny_skia::{IntRect, Pixmap, PixmapPaint, Transform};
use ud_scene::{DrawOp, SceneOptions, build_document, build_layer_with_folders};

/// Допустимый масштаб экспорта (1.0 — пиксель на единицу документа).
pub const SCALE_RANGE: RangeInclusive<f64> = 0.1..=8.0;
/// Наибольшие прозрачные поля вокруг обрезанной картинки, пиксели.
pub const MAX_PADDING: u32 = 1024;

/// Что экспортировать.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ImageTarget {
    /// Вся рабочая область (холст) одним изображением.
    Artboard,
    /// Каждый слой отдельным PNG в папку и манифест `layers.json`.
    Layers,
    /// Выбранные узлы: объекты, группы, слои или папки.
    Nodes {
        ids: Vec<NodeId>,
        /// Каждый узел своим файлом в папку; иначе — все одной картинкой.
        separate: bool,
    },
}

impl ImageTarget {
    /// Пишет ли цель несколько файлов в папку (иначе — один файл).
    #[must_use]
    pub const fn writes_folder(&self) -> bool {
        matches!(self, Self::Layers | Self::Nodes { separate: true, .. })
    }
}

/// Настройки экспорта картинок.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ImageOptions {
    /// Масштаб, см. [`SCALE_RANGE`].
    pub scale: f64,
    /// Прозрачные поля вокруг обрезанной картинки, пиксели экспорта.
    pub padding: u32,
    /// Рабочая область: залить фоном холста.
    pub background: bool,
    /// Слои: только видимые.
    pub visible_only: bool,
    /// Слои: обрезать по рисунку; иначе каждый размером с рабочую область.
    pub crop: bool,
}

impl Default for ImageOptions {
    fn default() -> Self {
        Self { scale: 1.0, padding: 0, background: true, visible_only: true, crop: true }
    }
}

/// Готовая картинка.
#[derive(Debug)]
pub struct RasterImage {
    pub pixmap: Pixmap,
    /// Левый верхний угол картинки относительно начала рабочей области,
    /// в пикселях экспорта; у вылезших за холст объектов бывает отрицательным.
    pub offset: [i64; 2],
}

impl RasterImage {
    #[must_use]
    pub fn size(&self) -> [u32; 2] {
        [self.pixmap.width(), self.pixmap.height()]
    }

    fn encode(&self, name: &str) -> Result<Vec<u8>, ExportError> {
        self.pixmap.encode_png().map_err(|_| ExportError::Png(name.to_owned()))
    }
}

/// Вся рабочая область: видимые слои без референсов, фон по выбору.
pub fn render_artboard(doc: &Document, opts: &ImageOptions) -> Result<RasterImage, ExportError> {
    let scale = clamp_scale(opts.scale);
    let (w, h) = scaled_canvas(doc, scale)?;
    let ops = build_document(
        doc,
        SceneOptions {
            background: opts.background,
            hidden_layers: false,
            layer_effects: true,
            focus: None,
            references: false,
        },
    );
    let pixmap = render_to_pixmap(&ops, w, h, Affine::scale(scale)).ok_or(ExportError::TooLarge(w, h))?;
    Ok(RasterImage { pixmap, offset: [0, 0] })
}

/// Узлы одной картинкой, обрезанной по рисунку; `None` — рисовать нечего.
/// Скрытый узел выбран явно, поэтому рисуется вместе со всем содержимым;
/// внутри видимого скрытые объекты пропускаются, как на холсте.
pub fn render_nodes(doc: &Document, ids: &[NodeId], opts: &ImageOptions) -> Result<Option<RasterImage>, ExportError> {
    render_cropped(&nodes_scene(doc, ids), opts)
}

/// Габариты рисунка узлов в единицах документа (для подсказки размера).
#[must_use]
pub fn nodes_bounds(doc: &Document, ids: &[NodeId]) -> Option<kurbo::Rect> {
    ud_scene::bounds(&nodes_scene(doc, ids))
}

/// Экспорт по цели: `out` — файл PNG или папка ([`ImageTarget::writes_folder`]).
pub fn export_images(
    doc: &Document,
    target: &ImageTarget,
    opts: &ImageOptions,
    out: &Path,
) -> Result<ExportReport, ExportError> {
    let mut report = ExportReport::default();
    match target {
        ImageTarget::Artboard => {
            let image = render_artboard(doc, opts)?;
            write_png(out, &image, "artboard", &mut report)?;
        }
        ImageTarget::Nodes { ids, separate: false } => {
            let image = render_nodes(doc, ids, opts)?.ok_or(ExportError::Empty)?;
            write_png(out, &image, &node_name(doc, ids.first().copied()), &mut report)?;
        }
        ImageTarget::Nodes { ids, separate: true } => {
            fs::create_dir_all(out).map_err(ExportError::io(out))?;
            let mut names = UniqueNames::default();
            for id in paint_order(doc, ids) {
                let name = node_name(doc, Some(id));
                match render_nodes(doc, &[id], opts)? {
                    Some(image) => {
                        let path = out.join(format!("{}.png", names.next(&slug(&name))));
                        write_png(&path, &image, &name, &mut report)?;
                    }
                    None => report.warnings.push(format!("«{name}» пуст — пропущен")),
                }
            }
            if report.files.is_empty() {
                return Err(ExportError::Empty);
            }
        }
        ImageTarget::Layers => export_layers(doc, opts, out, &mut report)?,
    }
    Ok(report)
}

/// Манифест папки слоёв: где каждая картинка лежит на рабочей области.
#[derive(Serialize)]
struct Manifest<'a> {
    generator: &'static str,
    /// Размер рабочей области в пикселях экспорта.
    canvas: [u32; 2],
    scale: f64,
    /// Снизу вверх.
    layers: Vec<ManifestLayer<'a>>,
}

#[derive(Serialize)]
struct ManifestLayer<'a> {
    name: &'a str,
    file: String,
    z: usize,
    visible: bool,
    /// Режим наложения: на прозрачном фоне его не запечь, поэтому он здесь.
    /// Прозрачность уже применена к пикселям.
    blend: BlendMode,
    /// Левый верхний угол картинки на рабочей области.
    offset: [i64; 2],
    size: [u32; 2],
}

fn export_layers(
    doc: &Document,
    opts: &ImageOptions,
    dir: &Path,
    report: &mut ExportReport,
) -> Result<(), ExportError> {
    fs::create_dir_all(dir).map_err(ExportError::io(dir))?;
    let scale = clamp_scale(opts.scale);
    let canvas = scaled_canvas(doc, scale)?;
    let mut layers = Vec::new();
    // Папки не экспортируются: их видимость, прозрачность и эффекты переходят на вложенные слои.
    for (z, id) in doc.export_layers().into_iter().enumerate() {
        let Some(node) = doc.node(id) else { continue };
        let (visible, _) = doc.effective_visibility(id);
        if opts.visible_only && !visible {
            continue;
        }
        let ops = node_scene(doc, id, !opts.visible_only);
        let image = if opts.crop {
            match render_cropped(&ops, opts)? {
                Some(image) => image,
                None => {
                    report.warnings.push(format!("слой «{}» пуст — пропущен", node.name));
                    continue;
                }
            }
        } else {
            let (w, h) = canvas;
            let pixmap = render_to_pixmap(&ops, w, h, Affine::scale(scale)).ok_or(ExportError::TooLarge(w, h))?;
            RasterImage { pixmap, offset: [0, 0] }
        };
        let file = format!("{z:02}_{}.png", slug(&node.name));
        write_png(&dir.join(&file), &image, &node.name, report)?;
        layers.push(ManifestLayer {
            name: &node.name,
            file,
            z,
            visible,
            blend: node.blend,
            offset: image.offset,
            size: image.size(),
        });
    }
    let manifest = Manifest {
        generator: concat!("UDrawThis ", env!("CARGO_PKG_VERSION")),
        canvas: [canvas.0, canvas.1],
        scale,
        layers,
    };
    let path = dir.join("layers.json");
    write_atomic(&path, serde_json::to_string_pretty(&manifest)?.as_bytes())?;
    report.files.push(path);
    Ok(())
}

fn write_png(path: &Path, image: &RasterImage, name: &str, report: &mut ExportReport) -> Result<(), ExportError> {
    write_atomic(path, &image.encode(name)?)?;
    report.files.push(path.to_owned());
    Ok(())
}

fn node_name(doc: &Document, id: Option<NodeId>) -> String {
    id.and_then(|id| doc.node(id)).map_or_else(|| "image".to_owned(), |n| n.name.clone())
}

/// Сцена выбранных узлов снизу вверх.
fn nodes_scene(doc: &Document, ids: &[NodeId]) -> Vec<DrawOp> {
    paint_order(doc, ids).into_iter().flat_map(|id| node_scene(doc, id, !doc.effective_visibility(id).0)).collect()
}

/// Сцена узла, как он выглядит на холсте: его прозрачность и режим, эффекты
/// слоёв и папок над ним и их прозрачность.
fn node_scene(doc: &Document, id: NodeId, hidden: bool) -> Vec<DrawOp> {
    let opts =
        SceneOptions { background: false, hidden_layers: hidden, layer_effects: true, focus: None, references: true };
    let mut ops = build_layer_with_folders(doc, id, opts);
    let mut inherited = 1.0;
    let mut parent = doc.node(id).and_then(|n| n.parent);
    while let Some(node) = parent.and_then(|p| doc.node(p)) {
        inherited *= node.opacity;
        parent = node.parent;
    }
    if inherited < 1.0 && !ops.is_empty() {
        ops.insert(0, DrawOp::PushLayer { blend: BlendMode::Normal, opacity: inherited, effects: Vec::new() });
        ops.push(DrawOp::PopLayer);
    }
    ops
}

/// Узлы в порядке отрисовки (снизу вверх), без вложенных в другие выбранные.
fn paint_order(doc: &Document, ids: &[NodeId]) -> Vec<NodeId> {
    fn walk(doc: &Document, children: &[NodeId], wanted: &HashSet<NodeId>, out: &mut Vec<NodeId>) {
        for &id in children {
            if wanted.contains(&id) {
                // Выбранный узел рисуется целиком, вложенные в него не повторяются.
                out.push(id);
            } else if let Some(node) = doc.node(id) {
                walk(doc, node.children(), wanted, out);
            }
        }
    }
    let wanted: HashSet<NodeId> = ids.iter().copied().collect();
    let mut out = Vec::with_capacity(ids.len());
    walk(doc, doc.layers(), &wanted, &mut out);
    out
}

/// Рендер сцены по её габаритам и обрезка по непрозрачным пикселям, плюс поля.
fn render_cropped(ops: &[DrawOp], opts: &ImageOptions) -> Result<Option<RasterImage>, ExportError> {
    let Some(bounds) = ud_scene::bounds(ops) else { return Ok(None) };
    let scale = clamp_scale(opts.scale);
    // Пиксель запаса на сглаживание с каждой стороны.
    let (x0, y0) = ((bounds.x0 * scale).floor() - 1.0, (bounds.y0 * scale).floor() - 1.0);
    let (x1, y1) = ((bounds.x1 * scale).ceil() + 1.0, (bounds.y1 * scale).ceil() + 1.0);
    if ![x0, y0, x1, y1].iter().all(|v| v.is_finite()) {
        return Ok(None);
    }
    let side = f64::from(MAX_SIDE);
    // Размеры проверены на диапазон: приведения безопасны.
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let (w, h) = ((x1 - x0).min(side * 2.0) as u32, (y1 - y0).min(side * 2.0) as u32);
    if w > MAX_SIDE || h > MAX_SIDE {
        return Err(ExportError::TooLarge(w, h));
    }
    let transform = Affine::translate((-x0, -y0)) * Affine::scale(scale);
    let pixmap = render_to_pixmap(ops, w, h, transform).ok_or(ExportError::TooLarge(w, h))?;
    let Some([cx0, cy0, cx1, cy1]) = alpha_bounds(&pixmap) else { return Ok(None) };
    let pad = opts.padding.min(MAX_PADDING);
    let (cw, ch) = (cx1 - cx0, cy1 - cy0);
    let (ow, oh) = (cw + 2 * pad, ch + 2 * pad);
    if ow > MAX_SIDE || oh > MAX_SIDE {
        return Err(ExportError::TooLarge(ow, oh));
    }
    #[allow(clippy::cast_possible_wrap)]
    let rect = IntRect::from_xywh(cx0 as i32, cy0 as i32, cw, ch).ok_or(ExportError::TooLarge(cw, ch))?;
    let content = pixmap.clone_rect(rect).ok_or(ExportError::TooLarge(cw, ch))?;
    let mut out = Pixmap::new(ow, oh).ok_or(ExportError::TooLarge(ow, oh))?;
    #[allow(clippy::cast_possible_wrap)]
    out.draw_pixmap(pad as i32, pad as i32, content.as_ref(), &PixmapPaint::default(), Transform::identity(), None);
    #[allow(clippy::cast_possible_truncation)]
    let offset = [x0 as i64 + i64::from(cx0) - i64::from(pad), y0 as i64 + i64::from(cy0) - i64::from(pad)];
    Ok(Some(RasterImage { pixmap: out, offset }))
}

fn clamp_scale(scale: f64) -> f64 {
    if scale.is_finite() { scale.clamp(*SCALE_RANGE.start(), *SCALE_RANGE.end()) } else { 1.0 }
}

/// Размер рабочей области в пикселях экспорта.
fn scaled_canvas(doc: &Document, scale: f64) -> Result<(u32, u32), ExportError> {
    let (cw, ch) = (doc.canvas.width, doc.canvas.height);
    if cw == 0 || ch == 0 {
        return Err(ExportError::Canvas(cw, ch));
    }
    // Не больше 16384 · 8: приведение безопасно, проверка ниже.
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let px = |v: u32| (f64::from(v) * scale).round().max(1.0) as u32;
    let (w, h) = (px(cw), px(ch));
    if w > MAX_SIDE || h > MAX_SIDE {
        return Err(ExportError::TooLarge(w, h));
    }
    Ok((w, h))
}

/// Имена файлов без повторов: «рука», «рука_2», «рука_3».
#[derive(Default)]
struct UniqueNames(HashSet<String>);

impl UniqueNames {
    fn next(&mut self, base: &str) -> String {
        let mut name = base.to_owned();
        let mut n = 1;
        while !self.0.insert(name.clone()) {
            n += 1;
            name = format!("{base}_{n}");
        }
        name
    }
}

#[cfg(test)]
mod tests {
    use super::UniqueNames;

    #[test]
    fn unique_names_add_suffix() {
        let mut names = UniqueNames::default();
        assert_eq!(names.next("рука"), "рука");
        assert_eq!(names.next("рука"), "рука_2");
        assert_eq!(names.next("нога"), "нога");
        assert_eq!(names.next("рука_2"), "рука_2_2");
    }
}
