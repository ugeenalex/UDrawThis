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
/// Формат файлов экспорта картинок.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum FileFormat {
    #[default]
    Png,
    /// Без прозрачности: прозрачное заливается белым.
    Jpeg,
    /// Без потерь, с прозрачностью.
    Webp,
    /// Векторы: контуры, градиенты, встроенные картинки.
    Svg,
}

impl FileFormat {
    pub const ALL: [Self; 4] = [Self::Png, Self::Jpeg, Self::Webp, Self::Svg];

    #[must_use]
    pub const fn ext(self) -> &'static str {
        match self {
            Self::Png => "png",
            Self::Jpeg => "jpg",
            Self::Webp => "webp",
            Self::Svg => "svg",
        }
    }

    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Png => "PNG",
            Self::Jpeg => "JPEG",
            Self::Webp => "WebP",
            Self::Svg => "SVG",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ImageOptions {
    /// Масштаб, см. [`SCALE_RANGE`].
    pub scale: f64,
    /// Прозрачные поля вокруг обрезанной картинки, пиксели экспорта.
    pub padding: u32,
    /// Залить фоном холста, если он задан.
    pub background: bool,
    /// Слои: только видимые.
    pub visible_only: bool,
    /// Слои и выделенное: кадр — рабочая область, вылезшее за неё обрезано; иначе — границы
    /// рисунка с полями. У самой рабочей области это настройка холста (`Canvas::export_canvas`).
    pub crop: bool,
    pub format: FileFormat,
}

impl Default for ImageOptions {
    fn default() -> Self {
        Self { scale: 1.0, padding: 0, background: false, visible_only: true, crop: false, format: FileFormat::Png }
    }
}

/// Готовая картинка.
#[derive(Debug)]
pub struct RasterImage {
    pub pixmap: Pixmap,
    /// Левый верхний угол картинки относительно начала рабочей области,
    /// в пикселях экспорта; у вылезших за холст объектов бывает отрицательным.
    pub offset: [i64; 2],
    /// Сцена, из которой нарисована картинка (для SVG).
    pub scene: Vec<DrawOp>,
}

impl RasterImage {
    #[must_use]
    pub fn size(&self) -> [u32; 2] {
        [self.pixmap.width(), self.pixmap.height()]
    }

    fn encode(&self, name: &str, format: FileFormat, scale: f64) -> Result<(Vec<u8>, bool), ExportError> {
        let fail = || ExportError::Png(name.to_owned());
        let rgba = || {
            let mut img = ::image::RgbaImage::new(self.pixmap.width(), self.pixmap.height());
            for (dst, src) in img.pixels_mut().zip(self.pixmap.pixels()) {
                let c = src.demultiply();
                *dst = ::image::Rgba([c.red(), c.green(), c.blue(), c.alpha()]);
            }
            img
        };
        let mut out = std::io::Cursor::new(Vec::new());
        match format {
            FileFormat::Png => return Ok((self.pixmap.encode_png().map_err(|_| fail())?, false)),
            FileFormat::Webp => {
                rgba().write_to(&mut out, ::image::ImageFormat::WebP).map_err(|_| fail())?;
            }
            FileFormat::Jpeg => {
                // прозрачное — на белом: в JPEG альфы нет
                let img = rgba();
                let flat = ::image::RgbImage::from_fn(img.width(), img.height(), |x, y| {
                    let p = img.get_pixel(x, y).0;
                    let a = u16::from(p[3]);
                    let mix = |c: u8| ((u16::from(c) * a + 255 * (255 - a)) / 255) as u8;
                    ::image::Rgb([mix(p[0]), mix(p[1]), mix(p[2])])
                });
                ::image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, 92)
                    .encode_image(&flat)
                    .map_err(|_| fail())?;
            }
            FileFormat::Svg => {
                #[allow(clippy::cast_precision_loss)]
                let view = kurbo::Rect::from_origin_size(
                    (self.offset[0] as f64 / scale, self.offset[1] as f64 / scale),
                    (f64::from(self.pixmap.width()) / scale, f64::from(self.pixmap.height()) / scale),
                );
                let (svg, effects) = crate::svg::document(&self.scene, view, self.size());
                return Ok((svg.into_bytes(), effects));
            }
        }
        Ok((out.into_inner(), false))
    }
}

/// Масштаб и поля рендера: экспорт — по настройкам, предпросмотр — уменьшенные.
#[derive(Clone, Copy, Debug)]
struct Px {
    scale: f64,
    padding: u32,
}

impl Px {
    fn new(opts: &ImageOptions, preview: f64) -> Self {
        let preview = if preview.is_finite() { preview.clamp(0.001, 1.0) } else { 1.0 };
        // Поля в пикселях экспорта уменьшаются вместе с картинкой.
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let padding = (f64::from(opts.padding.min(MAX_PADDING)) * preview).round() as u32;
        Self { scale: clamp_scale(opts.scale) * preview, padding }
    }
}

/// Кадр картинки: рабочая область или границы рисунка, с фоном холста или без.
#[derive(Clone, Copy, Debug)]
struct Frame {
    canvas: bool,
    background: bool,
}

impl From<&ImageOptions> for Frame {
    fn from(o: &ImageOptions) -> Self {
        Self { canvas: o.crop, background: o.background }
    }
}

/// Вся рабочая область: видимые слои без референсов, фон по выбору.
pub fn render_artboard(doc: &Document, opts: &ImageOptions) -> Result<RasterImage, ExportError> {
    artboard(doc, opts.background, Px::new(opts, 1.0))
}

fn artboard(doc: &Document, background: bool, px: Px) -> Result<RasterImage, ExportError> {
    let ops = build_document(
        doc,
        SceneOptions {
            background: false,
            hidden_layers: false,
            layer_effects: true,
            focus: None,
            references: false,
            own: false,
            clip: true,
        },
    );
    render_framed(doc, ops, Frame { canvas: doc.canvas.export_canvas, background }, px)?.ok_or(ExportError::Empty)
}

/// Сцена в кадре; `None` — кадр по рисунку, а рисовать нечего. Фон — нижняя операция сцены,
/// а не подложка под готовой картинкой: режимы наложения смешиваются с ним, как на холсте.
fn render_framed(
    doc: &Document,
    mut ops: Vec<DrawOp>,
    frame: Frame,
    px: Px,
) -> Result<Option<RasterImage>, ExportError> {
    let background = doc.canvas.background.filter(|_| frame.background);
    let fill =
        |rect: kurbo::Rect, color| DrawOp::solid(kurbo::Shape::to_path(&rect, 0.1), ud_model::FillRule::NonZero, color);
    if frame.canvas {
        let (w, h) = scaled_canvas(doc, px.scale)?;
        if let Some(color) = background {
            let canvas = kurbo::Rect::new(0.0, 0.0, f64::from(doc.canvas.width), f64::from(doc.canvas.height));
            ops.insert(0, fill(canvas, color));
        }
        let pixmap = render_to_pixmap(&ops, w, h, Affine::scale(px.scale)).ok_or(ExportError::TooLarge(w, h))?;
        return Ok(Some(RasterImage { pixmap, offset: [0, 0], scene: ops }));
    }
    let Some(mut image) = render_cropped(&ops, px)? else { return Ok(None) };
    if let Some(color) = background {
        let [w, h] = image.size();
        #[allow(clippy::cast_precision_loss)]
        let (x, y) = (image.offset[0] as f64, image.offset[1] as f64);
        let view = kurbo::Rect::from_origin_size((x, y), (f64::from(w), f64::from(h)));
        image.scene.insert(0, fill(view.scale_from_origin(1.0 / px.scale), color));
        let transform = Affine::translate((-x, -y)) * Affine::scale(px.scale);
        image.pixmap = render_to_pixmap(&image.scene, w, h, transform).ok_or(ExportError::TooLarge(w, h))?;
    }
    Ok(Some(image))
}

/// Узлы одной картинкой в кадре из настроек; `None` — рисовать нечего.
/// Скрытый узел выбран явно, поэтому рисуется вместе со всем содержимым;
/// внутри видимого скрытые объекты пропускаются, как на холсте.
pub fn render_nodes(doc: &Document, ids: &[NodeId], opts: &ImageOptions) -> Result<Option<RasterImage>, ExportError> {
    framed_nodes(doc, ids, opts, Px::new(opts, 1.0))
}

fn framed_nodes(
    doc: &Document,
    ids: &[NodeId],
    opts: &ImageOptions,
    px: Px,
) -> Result<Option<RasterImage>, ExportError> {
    let ops = nodes_scene(doc, ids);
    if ops.is_empty() { Ok(None) } else { render_framed(doc, ops, opts.into(), px) }
}

/// Габариты рисунка узлов в единицах документа (для подсказки размера).
#[must_use]
pub fn nodes_bounds(doc: &Document, ids: &[NodeId]) -> Option<kurbo::Rect> {
    ud_scene::bounds(&nodes_scene(doc, ids))
}

/// Одна картинка экспорта до записи.
#[derive(Debug)]
pub struct PlannedImage {
    /// Имя узла или слоя.
    pub name: String,
    /// Имя файла в папке экспорта (у целей одним файлом — предлагаемое).
    pub file: String,
    pub image: RasterImage,
    layer: Option<LayerInfo>,
}

#[derive(Clone, Copy, Debug)]
struct LayerInfo {
    z: usize,
    visible: bool,
    blend: BlendMode,
}

/// Всё, что запишет экспорт: картинки по порядку и предупреждения о пропущенном.
#[derive(Debug)]
pub struct Plan {
    pub images: Vec<PlannedImage>,
    pub warnings: Vec<String>,
    /// Размер рабочей области в пикселях рендера.
    canvas: (u32, u32),
    scale: f64,
}

/// Картинки экспорта по цели без записи на диск. `preview` ≤ 1 уменьшает всё
/// (масштаб и поля) для предпросмотра; 1 — ровно то, что будет записано.
pub fn plan(doc: &Document, target: &ImageTarget, opts: &ImageOptions, preview: f64) -> Result<Plan, ExportError> {
    let px = Px::new(opts, preview);
    // Выделенное без обрезки от размера рабочей области не зависит.
    let canvas =
        if matches!(target, ImageTarget::Nodes { .. }) && !opts.crop { (0, 0) } else { scaled_canvas(doc, px.scale)? };
    let mut plan = Plan { images: Vec::new(), warnings: Vec::new(), canvas, scale: px.scale };
    match target {
        ImageTarget::Artboard => {
            let image = artboard(doc, opts.background, px)?;
            plan.images.push(PlannedImage {
                name: "artboard".to_owned(),
                file: format!("artboard.{}", opts.format.ext()),
                image,
                layer: None,
            });
        }
        ImageTarget::Nodes { ids, separate: false } => {
            let image = framed_nodes(doc, ids, opts, px)?.ok_or(ExportError::Empty)?;
            let name = node_name(doc, ids.first().copied());
            plan.images.push(PlannedImage {
                file: format!("{}.{}", slug(&name), opts.format.ext()),
                name,
                image,
                layer: None,
            });
        }
        ImageTarget::Nodes { ids, separate: true } => {
            let mut names = UniqueNames::default();
            for id in paint_order(doc, ids) {
                let name = node_name(doc, Some(id));
                match framed_nodes(doc, &[id], opts, px)? {
                    Some(image) => {
                        let file = format!("{}.{}", names.next(&slug(&name)), opts.format.ext());
                        plan.images.push(PlannedImage { name, file, image, layer: None });
                    }
                    None => plan.warnings.push(format!("«{name}» пуст — пропущен")),
                }
            }
            if plan.images.is_empty() {
                return Err(ExportError::Empty);
            }
        }
        ImageTarget::Layers => plan_layers(doc, opts, px, &mut plan)?,
    }
    Ok(plan)
}

/// Экспорт по цели: `out` — файл PNG или папка ([`ImageTarget::writes_folder`]).
pub fn export_images(
    doc: &Document,
    target: &ImageTarget,
    opts: &ImageOptions,
    out: &Path,
) -> Result<ExportReport, ExportError> {
    let plan = plan(doc, target, opts, 1.0)?;
    let mut report = ExportReport { warnings: plan.warnings.clone(), ..ExportReport::default() };
    if !target.writes_folder() {
        let first = plan.images.first().ok_or(ExportError::Empty)?;
        write_image(out, &first.image, &first.name, opts.format, plan.scale, &mut report)?;
        return Ok(report);
    }
    fs::create_dir_all(out).map_err(ExportError::io(out))?;
    for planned in &plan.images {
        write_image(&out.join(&planned.file), &planned.image, &planned.name, opts.format, plan.scale, &mut report)?;
    }
    if matches!(target, ImageTarget::Layers) {
        write_manifest(&plan, out, &mut report)?;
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
    file: &'a str,
    z: usize,
    visible: bool,
    /// Режим наложения: на прозрачном фоне его не запечь, поэтому он здесь.
    /// Прозрачность уже применена к пикселям.
    blend: BlendMode,
    /// Левый верхний угол картинки на рабочей области.
    offset: [i64; 2],
    size: [u32; 2],
}

fn plan_layers(doc: &Document, opts: &ImageOptions, px: Px, plan: &mut Plan) -> Result<(), ExportError> {
    // Папки и маски не экспортируются: их видимость, прозрачность, эффекты и форма маски
    // переходят на вложенные слои.
    for (z, id) in doc.export_layers().into_iter().enumerate() {
        let Some(node) = doc.node(id).filter(|n| !n.is_mask()) else { continue };
        let (visible, _) = doc.effective_visibility(id);
        if opts.visible_only && !visible {
            continue;
        }
        let ops = node_scene(doc, id, !opts.visible_only, true);
        let Some(image) = render_framed(doc, ops, opts.into(), px)? else {
            plan.warnings.push(format!("слой «{}» пуст — пропущен", node.name));
            continue;
        };
        plan.images.push(PlannedImage {
            name: node.name.clone(),
            file: format!("{z:02}_{}.{}", slug(&node.name), opts.format.ext()),
            image,
            layer: Some(LayerInfo { z, visible, blend: node.blend }),
        });
    }
    Ok(())
}

fn write_manifest(plan: &Plan, dir: &Path, report: &mut ExportReport) -> Result<(), ExportError> {
    let layers = plan
        .images
        .iter()
        .filter_map(|p| {
            p.layer.map(|l| ManifestLayer {
                name: &p.name,
                file: &p.file,
                z: l.z,
                visible: l.visible,
                blend: l.blend,
                offset: p.image.offset,
                size: p.image.size(),
            })
        })
        .collect();
    let manifest = Manifest {
        generator: concat!("UDrawThis ", env!("CARGO_PKG_VERSION")),
        canvas: [plan.canvas.0, plan.canvas.1],
        scale: plan.scale,
        layers,
    };
    let path = dir.join("layers.json");
    write_atomic(&path, serde_json::to_string_pretty(&manifest)?.as_bytes())?;
    report.files.push(path);
    Ok(())
}

fn write_image(
    path: &Path,
    image: &RasterImage,
    name: &str,
    format: FileFormat,
    scale: f64,
    report: &mut ExportReport,
) -> Result<(), ExportError> {
    let (bytes, lost_effects) = image.encode(name, format, scale)?;
    if lost_effects && !report.warnings.iter().any(|w| w.starts_with("цвет, яркость")) {
        report.warnings.push("цвет, яркость, шум и размытие фона слоёв в SVG не переносятся".to_owned());
    }
    write_atomic(path, &bytes)?;
    report.files.push(path.to_owned());
    Ok(())
}

fn node_name(doc: &Document, id: Option<NodeId>) -> String {
    id.and_then(|id| doc.node(id)).map_or_else(|| "image".to_owned(), |n| n.name.clone())
}

/// Сцена выбранных узлов снизу вверх.
fn nodes_scene(doc: &Document, ids: &[NodeId]) -> Vec<DrawOp> {
    paint_order(doc, ids)
        .into_iter()
        .flat_map(|id| node_scene(doc, id, !doc.effective_visibility(id).0, false))
        .collect()
}

/// Сцена узла, как он выглядит на холсте: его прозрачность и режим, маски, эффекты
/// слоёв и папок над ним и их прозрачность. `own` — без слоёв, вложенных в него.
fn node_scene(doc: &Document, id: NodeId, hidden: bool, own: bool) -> Vec<DrawOp> {
    let opts = SceneOptions {
        background: false,
        hidden_layers: hidden,
        layer_effects: true,
        focus: None,
        references: true,
        own,
        clip: true,
    };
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
fn render_cropped(ops: &[DrawOp], px: Px) -> Result<Option<RasterImage>, ExportError> {
    let Some(bounds) = ud_scene::bounds(ops) else { return Ok(None) };
    let scale = px.scale;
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
    let pad = px.padding;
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
    Ok(Some(RasterImage { pixmap: out, offset, scene: ops.to_vec() }))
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
