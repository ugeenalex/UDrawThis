//! Сборщик сцены: модель → плоский список [`DrawOp`] → бэкенд.
//!
//! Холст и экспорт строятся одним и тем же кодом, поэтому PNG совпадает
//! с тем, что видно на экране. Обводки разворачиваются в заливки здесь,
//! бэкенды умеют только заливать пути.

use kurbo::{Affine, BezPath, PathEl, Point, Rect, Shape};
use std::collections::VecDeque;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::sync::Mutex;
use ud_geom::boolean::{BoolOp, Region, combine_paths};
use ud_model::{
    BlendMode, BrushKind, Document, Effect, FillRule, GradientKind, GradientStop, ImageId, LineCap, LineJoin, NodeId,
    NodeKind, Paint, Pixels, Rgba, StrokeAlign, StrokeStyle, Style,
};

/// Операция отрисовки, независимая от бэкенда.
#[derive(Clone, Debug, PartialEq)]
pub enum DrawOp {
    /// Начать изолированный слой; закрывается [`DrawOp::PopLayer`].
    PushLayer {
        blend: BlendMode,
        opacity: f32,
        /// Эффекты слоя или папки: применяются к содержимому до наложения.
        /// Пустой список — обычный слой.
        effects: Vec<Effect>,
    },
    Fill {
        path: BezPath,
        rule: FillRule,
        paint: OpPaint,
    },
    PopLayer,
}

impl DrawOp {
    /// Заливка сплошным цветом.
    #[must_use]
    pub const fn solid(path: BezPath, rule: FillRule, color: Rgba) -> Self {
        Self::Fill { path, rule, paint: OpPaint::Solid(color) }
    }
}

/// Чем залить путь.
#[derive(Clone, Debug, PartialEq)]
pub enum OpPaint {
    Solid(Rgba),
    /// Картинка; `transform` переводит её пиксели в координаты документа.
    Image {
        pixels: Pixels,
        transform: Affine,
        opacity: f32,
        /// Повторять по плоскости (текстура) или тянуть край (штамп кисти).
        repeat: bool,
        /// Сглаживать при увеличении; `false` — пикселями (запечённые эффекты).
        smooth: bool,
    },
    /// Градиент с прозрачностью точек, уже умноженной на прозрачность фигуры.
    /// Цилиндрический приходит линейным с отражёнными точками.
    Gradient {
        radial: bool,
        /// Линейный — от `start` к `end`; радиальный — центр `start`, радиус до `end`.
        start: Point,
        end: Point,
        stops: Vec<GradientStop>,
    },
}

/// Откуда сборщик берёт пиксели картинок.
pub trait ImageSource {
    fn pixels(&self, id: ImageId) -> Option<&Pixels>;
}

impl ImageSource for Document {
    fn pixels(&self, id: ImageId) -> Option<&Pixels> {
        self.image(id)?.pixels.as_ref()
    }
}

/// Без картинок: текстуры пропускаются (превью кистей без документа).
impl ImageSource for () {
    fn pixels(&self, _: ImageId) -> Option<&Pixels> {
        None
    }
}

/// Бэкенд, который умеет исполнить список операций.
pub trait RenderBackend {
    type Target;
    /// `transform` переводит координаты документа в пиксели цели.
    fn render(&mut self, ops: &[DrawOp], transform: Affine, target: &mut Self::Target);
}

/// Что включить в сцену документа.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SceneOptions {
    pub background: bool,
    pub hidden_layers: bool,
    /// Применять ли прозрачность и режим наложения самого слоя
    /// (эффекты из [`ud_model::Effect`] применяются всегда).
    pub layer_effects: bool,
    /// Группа, в которую вошли двойным щелчком: всё вне её рисуется бледнее.
    pub focus: Option<NodeId>,
    /// Рисовать ли слои-референсы (на холсте видны, в экспорт рабочей области не попадают).
    pub references: bool,
}

impl Default for SceneOptions {
    fn default() -> Self {
        Self { background: true, hidden_layers: false, layer_effects: true, focus: None, references: true }
    }
}

/// Во сколько раз бледнее рисуются фигуры вне группы, в которую вошли.
pub const UNFOCUSED_OPACITY: f32 = 0.3;

/// Допуск аппроксимации обводок в единицах документа.
const STROKE_TOLERANCE: f64 = 0.05;

/// Допуск сплющивания при обрезке обводки контуром: мельче, чем у самой обводки,
/// чтобы грани ломаной не были видны при увеличении.
const CLIP_TOLERANCE: f64 = 0.01;

/// Сцена всего документа (холст).
#[must_use]
pub fn build_document(doc: &Document, opts: SceneOptions) -> Vec<DrawOp> {
    let mut ops = Vec::new();
    if opts.background
        && let Some(color) = doc.canvas.background
    {
        let rect = Rect::new(0.0, 0.0, f64::from(doc.canvas.width), f64::from(doc.canvas.height));
        ops.push(DrawOp::solid(rect.to_path(0.1), FillRule::NonZero, color));
    }
    for &layer in doc.layers() {
        build_node(doc, layer, opts, &mut ops);
    }
    ops
}

/// Сцена одного слоя (для экспорта по слоям).
#[must_use]
pub fn build_layer(doc: &Document, layer: NodeId, opts: SceneOptions) -> Vec<DrawOp> {
    let mut ops = Vec::new();
    build_node(doc, layer, opts, &mut ops);
    ops
}

/// Сцена слоя для экспорта отдельной картинкой: поверх своих эффектов
/// применяются эффекты папок, в которых он лежит (от ближней к внешней).
/// Эффекты попиксельные, поэтому слой с эффектом папки выглядит так же,
/// как в составе папки на холсте.
#[must_use]
pub fn build_layer_with_folders(doc: &Document, layer: NodeId, opts: SceneOptions) -> Vec<DrawOp> {
    let mut ops = build_layer(doc, layer, opts);
    let mut parent = doc.node(layer).and_then(|n| n.parent);
    while let Some(node) = parent.and_then(|id| doc.node(id)) {
        let effects = ud_model::active_effects(node.effects());
        if !effects.is_empty() {
            ops.insert(0, DrawOp::PushLayer { blend: BlendMode::Normal, opacity: 1.0, effects });
            ops.push(DrawOp::PopLayer);
        }
        parent = node.parent;
    }
    ops
}

fn build_node(doc: &Document, id: NodeId, opts: SceneOptions, ops: &mut Vec<DrawOp>) {
    let Some(node) = doc.node(id) else { return };
    if (!node.visible && !opts.hidden_layers) || (node.is_reference() && !opts.references) {
        return;
    }
    let (opacity, blend) = if opts.layer_effects { (node.opacity, node.blend) } else { (1.0, BlendMode::Normal) };
    match &node.kind {
        NodeKind::Layer { children, .. } | NodeKind::Group { children } => {
            let effects = ud_model::active_effects(node.effects());
            // Обычный слой без прозрачности и эффектов не требует отдельного буфера.
            let isolated = blend != BlendMode::Normal || opacity < 1.0 || !effects.is_empty();
            if isolated {
                ops.push(DrawOp::PushLayer { blend, opacity, effects });
            }
            for &child in children {
                build_node(doc, child, opts, ops);
            }
            if isolated {
                ops.push(DrawOp::PopLayer);
            }
        }
        NodeKind::Shape { geometry, style } => {
            let path = geometry.to_bezpath();
            // Удалённая кисть не ломает фигуру: рисуется простая обводка.
            let brush = style.stroke.as_ref().and_then(|s| s.brush).and_then(|id| doc.brush(id)).map(|b| &b.kind);
            let dimmed = opts.focus.is_some_and(|focus| !doc.is_inside(id, focus));
            let opacity = if dimmed { opacity * UNFOCUSED_OPACITY } else { opacity };
            let pressure = match geometry {
                ud_model::Geometry::Freehand { samples, .. } => ud_brush::PressureProfile::from_samples(samples),
                _ => None,
            };
            push_shape_with_pressure(&path, style, brush, pressure.as_ref(), opacity, doc, ops);
        }
    }
}

/// Область обводки фигуры (как она рисуется: с кистью и нажимом пера) — для «Обводку
/// в объект». `None` — нет обводки, нулевая толщина или кисть из штампов-картинок.
#[must_use]
pub fn stroke_area(doc: &Document, id: NodeId) -> Option<BezPath> {
    let (geometry, style) = doc.shape(id)?;
    let stroke = style.stroke.as_ref().filter(|s| s.width > 0.0)?;
    let path = geometry.to_bezpath();
    let brush = stroke.brush.and_then(|b| doc.brush(b)).map(|b| &b.kind);
    let pressure = match geometry {
        ud_model::Geometry::Freehand { samples, .. } => ud_brush::PressureProfile::from_samples(samples),
        _ => None,
    };
    if matches!(brush, Some(BrushKind::Stamp { .. })) {
        return None;
    }
    let align = stroke.align_on(&path);
    let band = stroke_band(&path, stroke, align, brush, pressure.as_ref());
    Some(match align {
        StrokeAlign::Center => band,
        StrokeAlign::Inside => clip(&band, &path, style.fill_rule, BoolOp::Intersect),
        StrokeAlign::Outside => clip(&band, &path, style.fill_rule, BoolOp::Subtract),
    })
}

/// Полоса обводки вокруг контура. Для обводки внутри или снаружи она вдвое шире:
/// лишнюю половину потом закрывает или отрезает сама фигура.
fn stroke_band(
    path: &BezPath,
    stroke: &StrokeStyle,
    align: StrokeAlign,
    brush: Option<&BrushKind>,
    pressure: Option<&ud_brush::PressureProfile>,
) -> BezPath {
    let width = if align == StrokeAlign::Center { stroke.width } else { stroke.width * 2.0 };
    match (brush, pressure) {
        (Some(kind), _) => ud_brush::outline_with_pressure(path, width, kind, pressure, STROKE_TOLERANCE),
        (None, Some(_)) => {
            ud_brush::outline_with_pressure(path, width, &PLAIN_PRESSURE_STROKE, pressure, STROKE_TOLERANCE)
        }
        (None, None) => stroke_outline(path, stroke, width),
    }
}

/// Что и чем обрезано: ключ [`CLIPS`].
#[derive(PartialEq)]
struct ClipKey {
    a: BezPath,
    b: BezPath,
    even_odd: [bool; 2],
    op: BoolOp,
}

/// Обрезанные обводки: сцена собирается заново на каждую правку, а меняется в ней
/// обычно одна фигура. Недавние — в конце, вытесняются самые старые.
static CLIPS: Mutex<VecDeque<(u64, ClipKey, BezPath)>> = Mutex::new(VecDeque::new());
const CLIP_CACHE_SIZE: usize = 1024;

/// `a` и `b` (со своим правилом заливки) под операцией `op`; результат — ломаные
/// под ненулевое правило.
fn overlay(a: &BezPath, a_rule: FillRule, b: &BezPath, b_rule: FillRule, op: BoolOp) -> BezPath {
    let key = ClipKey { a: a.clone(), b: b.clone(), even_odd: [a_rule, b_rule].map(|r| r == FillRule::EvenOdd), op };
    let hash = path_hash(&[a, b]);
    let lock = || CLIPS.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    {
        let mut cache = lock();
        if let Some(entry) = cache.iter().position(|(h, k, _)| *h == hash && *k == key).and_then(|i| cache.remove(i)) {
            let out = entry.2.clone();
            cache.push_back(entry);
            return out;
        }
    }
    let out = polygons(&combine_paths(a, b, key.even_odd, op, CLIP_TOLERANCE));
    let mut cache = lock();
    if cache.len() >= CLIP_CACHE_SIZE {
        cache.pop_front();
    }
    cache.push_back((hash, key, out.clone()));
    out
}

/// Отпечаток координат: по нему кэш ищется без сравнения самих путей.
fn path_hash(paths: &[&BezPath]) -> u64 {
    let mut hasher = DefaultHasher::new();
    let mut point = |p: Point| (p.x.to_bits(), p.y.to_bits()).hash(&mut hasher);
    for el in paths.iter().flat_map(|p| p.elements()) {
        match *el {
            PathEl::MoveTo(p) | PathEl::LineTo(p) => point(p),
            PathEl::QuadTo(a, b) => [a, b].into_iter().for_each(&mut point),
            PathEl::CurveTo(a, b, c) => [a, b, c].into_iter().for_each(&mut point),
            PathEl::ClosePath => {}
        }
    }
    hasher.finish()
}

fn clip(band: &BezPath, shape: &BezPath, rule: FillRule, op: BoolOp) -> BezPath {
    overlay(band, FillRule::NonZero, shape, rule, op)
}

fn polygons(region: &Region) -> BezPath {
    let mut out = BezPath::new();
    for contour in region.iter().flatten() {
        for (i, &[x, y]) in contour.iter().enumerate() {
            if i == 0 { out.move_to((x, y)) } else { out.line_to((x, y)) }
        }
        out.close_path();
    }
    out
}

/// Перекрывает ли краска всё, что под ней.
fn is_opaque(paint: &OpPaint) -> bool {
    match paint {
        OpPaint::Solid(c) => c.a >= 1.0,
        OpPaint::Gradient { stops, .. } => stops.iter().all(|s| s.color.a >= 1.0),
        OpPaint::Image { .. } => false,
    }
}

/// Операции для одной фигуры: заливка и обводка (простая или кистью).
pub fn push_shape(
    path: &BezPath,
    style: &Style,
    brush: Option<&BrushKind>,
    opacity: f32,
    images: &impl ImageSource,
    ops: &mut Vec<DrawOp>,
) {
    push_shape_with_pressure(path, style, brush, None, opacity, images, ops);
}

/// То же с нажимом пера: штрих карандаша меняет ширину вдоль пути
/// (у текстурной кисти — размер штампов).
pub fn push_shape_with_pressure(
    path: &BezPath,
    style: &Style,
    brush: Option<&BrushKind>,
    pressure: Option<&ud_brush::PressureProfile>,
    opacity: f32,
    images: &impl ImageSource,
    ops: &mut Vec<DrawOp>,
) {
    let rule = style.fill_rule;
    let mut push = |path: BezPath, rule: FillRule, paint: OpPaint| ops.push(DrawOp::Fill { path, rule, paint });
    let fill = style.fill.as_ref().and_then(|p| op_paint(p, opacity, images));
    let stroke = style.stroke.as_ref().filter(|s| s.width > 0.0);
    // штампы — картинки, контуром их не обрезать: они всегда посередине
    if let (Some(stroke), Some(&BrushKind::Stamp { image, spacing, rotate, tint })) = (stroke, brush) {
        if let Some(fill) = fill {
            push(path.clone(), rule, fill);
        }
        if let Some(pixels) = images.pixels(image) {
            let step = ud_brush::stamp_step(spacing, stroke.width);
            push_stamps(path, stroke, pixels, StampLayout { step, rotate, tint, pressure }, opacity, ops);
        }
        return;
    }
    let Some((stroke, paint)) = stroke.and_then(|s| Some((s, op_paint(&s.paint, opacity, images)?))) else {
        if let Some(fill) = fill {
            push(path.clone(), rule, fill);
        }
        return;
    };
    let align = stroke.align_on(path);
    let band = stroke_band(path, stroke, align, brush, pressure);
    // Заливка и обрезанная по тому же краю обводка сглаживались бы порознь, и на стыке
    // просвечивал бы фон или кайма заливки. Непрозрачные краски поэтому кладутся внахлёст.
    match (align, fill) {
        (StrokeAlign::Outside, Some(fill)) if is_opaque(&fill) => {
            push(band, FillRule::NonZero, paint);
            push(path.clone(), rule, fill);
        }
        (StrokeAlign::Inside, Some(fill)) if is_opaque(&paint) && brush.is_none() => {
            push(path.clone(), rule, paint);
            push(overlay(path, rule, &band, FillRule::NonZero, BoolOp::Subtract), FillRule::NonZero, fill);
        }
        (align, fill) => {
            if let Some(fill) = fill {
                push(path.clone(), rule, fill);
            }
            let outline = match align {
                StrokeAlign::Center => band,
                StrokeAlign::Inside => clip(&band, path, rule, BoolOp::Intersect),
                StrokeAlign::Outside => clip(&band, path, rule, BoolOp::Subtract),
            };
            push(outline, FillRule::NonZero, paint);
        }
    }
}

/// Краска модели → краска операции; текстура без пикселей не рисуется.
fn op_paint(paint: &Paint, opacity: f32, images: &impl ImageSource) -> Option<OpPaint> {
    match paint {
        Paint::Solid(color) => Some(OpPaint::Solid(color.with_alpha_factor(opacity))),
        Paint::Gradient(g) => Some(OpPaint::Gradient {
            radial: g.kind == GradientKind::Radial,
            start: g.start,
            end: g.end,
            stops: g
                .render_stops()
                .into_iter()
                .map(|s| GradientStop { offset: s.offset.clamp(0.0, 1.0), color: s.color.with_alpha_factor(opacity) })
                .collect(),
        }),
        Paint::Texture(t) => images.pixels(t.image).map(|pixels| OpPaint::Image {
            pixels: pixels.clone(),
            transform: t.transform,
            opacity: (t.opacity * opacity).clamp(0.0, 1.0),
            repeat: true,
            smooth: true,
        }),
    }
}

/// Как штампы текстурной кисти ложатся вдоль пути.
struct StampLayout<'a> {
    step: f64,
    rotate: bool,
    tint: bool,
    /// Нажим пера: штамп уменьшается вместе с шириной.
    pressure: Option<&'a ud_brush::PressureProfile>,
}

/// Штампы текстурной кисти: высота штампа равна ширине обводки, пропорции картинки сохраняются.
fn push_stamps(
    path: &BezPath,
    stroke: &StrokeStyle,
    pixels: &Pixels,
    layout: StampLayout<'_>,
    opacity: f32,
    ops: &mut Vec<DrawOp>,
) {
    let StampLayout { step, rotate, tint, pressure } = layout;
    let (w, h) = (f64::from(pixels.width()), f64::from(pixels.height()));
    let (pixels, alpha) = match (tint, &stroke.paint) {
        // Градиентная обводка тонирует штамп своим первым цветом.
        (true, paint @ (Paint::Solid(_) | Paint::Gradient(_))) => {
            (tinted(pixels, paint.preview_color().unwrap_or(Rgba::BLACK)), opacity)
        }
        (false, Paint::Solid(color)) => (pixels.clone(), color.a * opacity),
        (false, Paint::Gradient(_)) => (pixels.clone(), opacity),
        // Текстурную обводку тонировать нечем: штамп рисуется как есть.
        (_, Paint::Texture(t)) => (pixels.clone(), t.opacity * opacity),
    };
    let unit = Rect::new(0.0, 0.0, w, h);
    for stamp in ud_brush::stamps(path, step, STROKE_TOLERANCE) {
        let scale = stroke.width * pressure.map_or(1.0, |p| p.factor(stamp.t)) / h;
        let angle = if rotate { stamp.angle } else { 0.0 };
        let transform = Affine::translate(stamp.center.to_vec2())
            * Affine::rotate(angle)
            * Affine::scale(scale)
            * Affine::translate((-w / 2.0, -h / 2.0));
        ops.push(DrawOp::Fill {
            path: transform * unit.to_path(0.1),
            rule: FillRule::NonZero,
            paint: OpPaint::Image { pixels: pixels.clone(), transform, opacity: alpha, repeat: false, smooth: true },
        });
    }
}

/// Тонированные копии штампов: ключ пикселей должен жить между кадрами,
/// иначе GPU-бэкенд загружал бы картинку заново на каждую перестройку сцены.
static TINTS: Mutex<Vec<(u64, [u8; 4], Pixels)>> = Mutex::new(Vec::new());
const TINT_CACHE_SIZE: usize = 32;

fn tinted(pixels: &Pixels, color: Rgba) -> Pixels {
    let rgba = color.to_rgba8();
    let mut cache = TINTS.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    if let Some(pos) = cache.iter().position(|(key, c, _)| *key == pixels.key() && *c == rgba) {
        // Недавно использованные — в конец: вытесняются самые старые.
        let entry = cache.remove(pos);
        let out = entry.2.clone();
        cache.push(entry);
        return out;
    }
    let out = pixels.tinted([color.r, color.g, color.b], color.a);
    if cache.len() >= TINT_CACHE_SIZE {
        cache.remove(0);
    }
    cache.push((pixels.key(), rgba, out.clone()));
    out
}

/// Простая обводка с нажимом: круглый кончик без сужений.
const PLAIN_PRESSURE_STROKE: BrushKind = BrushKind::Profile { taper_start: 0.0, taper_end: 0.0, taper_min: 1.0 };

fn stroke_outline(path: &BezPath, stroke: &StrokeStyle, width: f64) -> BezPath {
    kurbo::stroke(
        path.iter(),
        &kurbo::Stroke::new(width)
            .with_join(map_join(stroke.join))
            .with_start_cap(map_cap(stroke.cap))
            .with_end_cap(map_cap(stroke.cap)),
        &kurbo::StrokeOpts::default(),
        STROKE_TOLERANCE,
    )
}

const fn map_cap(cap: LineCap) -> kurbo::Cap {
    match cap {
        LineCap::Butt => kurbo::Cap::Butt,
        LineCap::Round => kurbo::Cap::Round,
        LineCap::Square => kurbo::Cap::Square,
    }
}

const fn map_join(join: LineJoin) -> kurbo::Join {
    match join {
        LineJoin::Miter => kurbo::Join::Miter,
        LineJoin::Round => kurbo::Join::Round,
        LineJoin::Bevel => kurbo::Join::Bevel,
    }
}

/// Габариты непустых заливок сцены. Слой с размытием или тенью расширяет габариты
/// своего содержимого на их вылет.
#[must_use]
pub fn bounds(ops: &[DrawOp]) -> Option<Rect> {
    // на каждом уровне вложенности — габариты содержимого и вылет эффектов слоя
    let mut stack: Vec<(Option<Rect>, f64)> = vec![(None, 0.0)];
    let union = |a: Option<Rect>, b: Option<Rect>| match (a, b) {
        (Some(a), Some(b)) => Some(a.union(b)),
        (a, b) => a.or(b),
    };
    for op in ops {
        match op {
            DrawOp::Fill { path, .. } if !path.is_empty() => {
                let top = stack.last_mut().expect("root level");
                top.0 = union(top.0, Some(path.bounding_box()));
            }
            DrawOp::Fill { .. } => {}
            DrawOp::PushLayer { effects, .. } => stack.push((None, ud_model::effects_margin(effects))),
            DrawOp::PopLayer if stack.len() > 1 => {
                let (inner, margin) = stack.pop().expect("checked");
                let top = stack.last_mut().expect("root level");
                top.0 = union(top.0, inner.map(|r| r.inflate(margin, margin)));
            }
            DrawOp::PopLayer => {}
        }
    }
    while stack.len() > 1 {
        let (inner, margin) = stack.pop().expect("checked");
        let top = stack.last_mut().expect("root level");
        top.0 = union(top.0, inner.map(|r| r.inflate(margin, margin)));
    }
    stack.pop().and_then(|(r, _)| r)
}

#[cfg(test)]
mod tests {
    use super::*;
    use kurbo::Point;
    use ud_model::{BezierNode, BezierPath, Command, Geometry, History, Node, command::AddNode};

    fn doc_with_line() -> Document {
        let mut doc = Document::default();
        let layer = doc.layers()[0];
        let geom = Geometry::Bezier(BezierPath {
            nodes: vec![BezierNode::corner(Point::new(10.0, 10.0)), BezierNode::corner(Point::new(100.0, 10.0))],
            closed: false,
        });
        History::default()
            .execute(
                &mut doc,
                Box::new(AddNode::new("", Node::shape("линия", geom, Style::default()), Some(layer), None)),
            )
            .unwrap();
        doc
    }

    #[test]
    fn stroke_is_expanded_to_fill() {
        let doc = doc_with_line();
        let ops = build_document(&doc, SceneOptions { background: false, ..SceneOptions::default() });
        assert_eq!(ops.len(), 1);
        let b = bounds(&ops).unwrap();
        // Ширина 3 и круглые концы: 1.5 в каждую сторону.
        assert!((b.x0 - 8.5).abs() < 0.1 && (b.x1 - 101.5).abs() < 0.1, "{b:?}");
    }

    #[test]
    fn texture_fill_and_stamp_brush_produce_image_ops() {
        use ud_model::{BrushDef, ImageAsset, Pixels, Texture, command::AddBrush};
        let mut doc = Document::default();
        let layer = doc.layers()[0];
        let px = Pixels::new(2, 2, vec![255; 16]).unwrap();
        let image = doc.add_image(ImageAsset::new("t", "png", std::sync::Arc::from(&b""[..]), px));
        let mut history = History::default();
        let mut add = AddBrush::new(BrushDef { name: "Штамп".into(), kind: BrushKind::default_stamp(image) });
        add.apply(&mut doc).unwrap();
        let brush = add.created().unwrap();
        let geom = Geometry::Bezier(BezierPath {
            nodes: vec![BezierNode::corner(Point::new(0.0, 0.0)), BezierNode::corner(Point::new(100.0, 0.0))],
            closed: false,
        });
        let mut style = Style { fill: Some(Paint::Texture(Texture::at(image, Point::ZERO, 1.0))), ..Style::default() };
        style.stroke.as_mut().unwrap().brush = Some(brush);
        style.stroke.as_mut().unwrap().width = 10.0;
        history
            .execute(&mut doc, Box::new(AddNode::new("", Node::shape("s", geom, style), Some(layer), None)))
            .unwrap();
        let ops = build_document(&doc, SceneOptions { background: false, ..SceneOptions::default() });
        let images = ops.iter().filter(|op| matches!(op, DrawOp::Fill { paint: OpPaint::Image { .. }, .. })).count();
        // Заливка + штампы через 2.5 единицы на длине 100.
        assert_eq!(images, 1 + 41);
    }

    #[test]
    fn hidden_layer_is_skipped_unless_requested() {
        let mut doc = doc_with_line();
        let layer = doc.layers()[0];
        doc.set_visible(layer, false).unwrap();
        let opts = SceneOptions { background: false, ..SceneOptions::default() };
        assert!(build_document(&doc, opts).is_empty());
        assert_eq!(build_layer(&doc, layer, SceneOptions { hidden_layers: true, ..opts }).len(), 1);
    }

    /// Квадрат 100×100 с обводкой 10 в положении `align`; `hole` — ещё и дыра 40×40.
    fn aligned_square(align: StrokeAlign, fill: Option<Rgba>, hole: bool) -> (Document, NodeId, Vec<DrawOp>) {
        let square = |a: f64, b: f64| BezierPath {
            nodes: [(a, a), (b, a), (b, b), (a, b)].map(|p| BezierNode::corner(p.into())).to_vec(),
            closed: true,
        };
        let mut paths = vec![square(0.0, 100.0)];
        if hole {
            paths.push(square(30.0, 70.0));
        }
        let mut style = Style { fill: fill.map(Paint::Solid), fill_rule: FillRule::EvenOdd, ..Style::default() };
        style.stroke = Some(StrokeStyle { width: 10.0, align, ..StrokeStyle::default() });
        let mut doc = Document::default();
        let layer = doc.layers()[0];
        let node = Node::shape("s", Geometry::Compound(paths), style);
        History::default().execute(&mut doc, Box::new(AddNode::new("", node, Some(layer), None))).unwrap();
        let id = doc.children_of(Some(layer))[0];
        let ops = build_document(&doc, SceneOptions { background: false, ..SceneOptions::default() });
        (doc, id, ops)
    }

    /// Цвет сцены в точке: верхняя заливка, накрывшая её.
    fn color_at(ops: &[DrawOp], p: (f64, f64)) -> Option<Rgba> {
        ops.iter().rev().find_map(|op| match op {
            DrawOp::Fill { path, rule, paint: OpPaint::Solid(color) } => {
                let w = path.winding(p.into());
                (if *rule == FillRule::EvenOdd { w % 2 != 0 } else { w != 0 }).then_some(*color)
            }
            _ => None,
        })
    }

    #[test]
    fn stroke_align_moves_the_band() {
        let white = Rgba::new(1.0, 1.0, 1.0, 1.0);
        let glass = Rgba::new(1.0, 1.0, 1.0, 0.5);
        // точки: снаружи и внутри внешнего края, внутри и снаружи дыры
        let points = [(50.0, -3.0), (50.0, 3.0), (50.0, 33.0), (50.0, 27.0)];
        for fill in [None, Some(white), Some(glass)] {
            for (align, inked, reach) in [
                (StrokeAlign::Outside, [true, false, true, false], 10.0),
                (StrokeAlign::Center, [true; 4], 5.0),
                (StrokeAlign::Inside, [false, true, false, true], 0.0),
            ] {
                let (doc, id, ops) = aligned_square(align, fill, true);
                for (p, ink) in points.into_iter().zip(inked) {
                    assert_eq!(color_at(&ops, p) == Some(Rgba::BLACK), ink, "{align:?} {fill:?} {p:?}");
                }
                assert_eq!(color_at(&ops, (50.0, 15.0)), fill, "{align:?}: the body keeps its fill");
                assert_eq!(color_at(&ops, (50.0, 50.0)), None, "{align:?}: the hole stays empty");
                let b = bounds(&ops).unwrap();
                assert!((b.x0 + reach).abs() < 0.1 && (b.x1 - 100.0 - reach).abs() < 0.1, "{align:?} {b:?}");
                // «Обводку в объект» — та же полоса
                let area = stroke_area(&doc, id).unwrap();
                for (p, ink) in points.into_iter().zip(inked) {
                    assert_eq!(area.winding(p.into()) != 0, ink, "{align:?} area {p:?}");
                }
            }
        }
    }

    #[test]
    fn stroke_thicker_than_the_shape_fills_it() {
        let (_, _, ops) = {
            let (mut doc, id, _) = aligned_square(StrokeAlign::Inside, Some(Rgba::new(1.0, 0.0, 0.0, 1.0)), false);
            let mut style = doc.shape(id).unwrap().1.clone();
            style.stroke.as_mut().unwrap().width = 80.0;
            ud_model::command::SetStyle::new(id, style).apply(&mut doc).unwrap();
            let ops = build_document(&doc, SceneOptions { background: false, ..SceneOptions::default() });
            (doc, id, ops)
        };
        assert_eq!(color_at(&ops, (50.0, 50.0)), Some(Rgba::BLACK));
    }

    #[test]
    fn open_line_ignores_stroke_align() {
        let mut doc = doc_with_line();
        let before = build_document(&doc, SceneOptions::default());
        let id = doc.children_of(Some(doc.layers()[0]))[0];
        let mut style = doc.shape(id).unwrap().1.clone();
        style.stroke.as_mut().unwrap().align = StrokeAlign::Inside;
        ud_model::command::SetStyle::new(id, style).apply(&mut doc).unwrap();
        assert_eq!(build_document(&doc, SceneOptions::default()), before);
    }

    /// Все замкнутые примитивы понимают положение обводки, а не только пути с `ClosePath`.
    #[test]
    fn every_primitive_respects_stroke_align() {
        use ud_model::Primitive;
        let r = Rect::new(0.0, 0.0, 100.0, 80.0);
        for primitive in [Primitive::rect(r), Primitive::Ellipse { rect: r }] {
            let path = Geometry::Primitive(primitive).to_bezpath();
            for (align, reach) in [(StrokeAlign::Outside, 10.0), (StrokeAlign::Inside, 0.0)] {
                let stroke = StrokeStyle { width: 10.0, align, ..StrokeStyle::default() };
                let style = Style { fill: None, stroke: Some(stroke), ..Style::default() };
                let mut ops = Vec::new();
                push_shape(&path, &style, None, 1.0, &(), &mut ops);
                let b = bounds(&ops).unwrap();
                assert!((b.x0 + reach).abs() < 0.1 && (b.y1 - 80.0 - reach).abs() < 0.1, "{align:?} {b:?}");
            }
        }
    }
}
