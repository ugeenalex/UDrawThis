//! CPU-бэкенд на tiny-skia: детерминированный рендер для экспорта PNG,
//! тестов и (в v0.1) превью холста.

use kurbo::{Affine, BezPath, PathEl};
use tiny_skia::{
    Color, FillRule as SkFillRule, FilterQuality, GradientStop as SkStop, LinearGradient, Paint, Path, PathBuilder,
    Pattern, Pixmap, PixmapPaint, PixmapRef, RadialGradient, Shader, SpreadMode, Transform,
};
use ud_model::{BlendMode, Effect, EffectKind, FillRule, Rgba};
use ud_scene::{DrawOp, OpPaint, RenderBackend};

mod bake;
mod effects;
mod spatial;

pub use bake::EffectBaker;
pub use effects::apply_effects;
pub use tiny_skia;

#[derive(Debug, Default)]
pub struct CpuBackend;

struct LayerFrame {
    pixmap: Pixmap,
    blend: BlendMode,
    opacity: f32,
    effects: Vec<Effect>,
    /// Маска: оставляет от слоя под собой то, что закрывает.
    mask: bool,
}

impl RenderBackend for CpuBackend {
    type Target = Pixmap;

    fn render(&mut self, ops: &[DrawOp], transform: Affine, target: &mut Pixmap) {
        let xf = to_sk_transform(transform);
        let to_doc = transform.inverse();
        let (w, h) = (target.width(), target.height());
        let mut stack: Vec<LayerFrame> = Vec::new();

        for op in ops {
            match op {
                DrawOp::PushLayer { blend, opacity, effects } => {
                    let Some(pixmap) = Pixmap::new(w, h) else { continue };
                    stack.push(LayerFrame {
                        pixmap,
                        blend: *blend,
                        opacity: *opacity,
                        effects: effects.clone(),
                        mask: false,
                    });
                }
                DrawOp::PushMask => {
                    let Some(pixmap) = Pixmap::new(w, h) else { continue };
                    stack.push(LayerFrame {
                        pixmap,
                        blend: BlendMode::Normal,
                        opacity: 1.0,
                        effects: Vec::new(),
                        mask: true,
                    });
                }
                DrawOp::PopLayer => {
                    let Some(mut frame) = stack.pop() else { continue };
                    let shape = silhouette(&frame.effects, &frame.pixmap, to_doc);
                    apply_effects(&frame.effects, frame.pixmap.data_mut(), w, to_doc);
                    let dst = stack.last_mut().map_or(&mut *target, |f| &mut f.pixmap);
                    compose(dst, &frame, shape.as_ref(), to_doc);
                }
                DrawOp::Fill { path, rule, paint } => {
                    let Some(sk_path) = to_sk_path(path) else { continue };
                    let Some(shader) = to_shader(paint) else { continue };
                    let dst = stack.last_mut().map_or(&mut *target, |f| &mut f.pixmap);
                    let paint = Paint { shader, anti_alias: true, ..Paint::default() };
                    dst.fill_path(&sk_path, &paint, map_rule(*rule), xf, None);
                }
            }
        }
        // Незакрытые слои (ошибка сборщика) всё равно сводим, чтобы не потерять пиксели.
        while let Some(mut frame) = stack.pop() {
            apply_effects(&frame.effects, frame.pixmap.data_mut(), w, to_doc);
            let dst = stack.last_mut().map_or(&mut *target, |f| &mut f.pixmap);
            dst.draw_pixmap(0, 0, frame.pixmap.as_ref(), &PixmapPaint::default(), Transform::identity(), None);
        }
    }
}

/// Силуэт слоя для размытия фона: рисунок со всеми эффектами, кроме тени, — под тенью фон
/// остаётся резким, и сама тень от размытия фона не меняется. `None` — размытия фона нет.
/// `drawn` — слой до эффектов.
fn silhouette(effects: &[Effect], drawn: &Pixmap, to_doc: Affine) -> Option<Pixmap> {
    if !effects.iter().any(|e| e.is_active() && matches!(e.kind, EffectKind::BackdropBlur { .. })) {
        return None;
    }
    let mut shape = drawn.clone();
    let own: Vec<Effect> = effects.iter().filter(|e| !matches!(e.kind, EffectKind::Shadow { .. })).cloned().collect();
    let w = shape.width();
    apply_effects(&own, shape.data_mut(), w, to_doc);
    Some(shape)
}

/// Кладёт готовый слой на то, что под ним: сначала размытие фона под силуэтом `shape`,
/// затем сам слой с его режимом наложения и прозрачностью.
fn compose(dst: &mut Pixmap, layer: &LayerFrame, shape: Option<&Pixmap>, to_doc: Affine) {
    if let Some(shape) = shape {
        let w = dst.width();
        for e in layer.effects.iter().filter(|e| e.is_active()) {
            if let EffectKind::BackdropBlur { radius } = e.kind.clamped() {
                spatial::backdrop(dst.data_mut(), shape.data(), w, radius, to_doc);
            }
        }
    }
    let paint = PixmapPaint {
        opacity: layer.opacity.clamp(0.0, 1.0),
        blend_mode: if layer.mask { tiny_skia::BlendMode::DestinationIn } else { map_blend(layer.blend) },
        ..PixmapPaint::default()
    };
    dst.draw_pixmap(0, 0, layer.pixmap.as_ref(), &paint, Transform::identity(), None);
}

/// Рендер сцены в новый прозрачный pixmap заданного размера.
#[must_use]
pub fn render_to_pixmap(ops: &[DrawOp], width: u32, height: u32, transform: Affine) -> Option<Pixmap> {
    let mut pixmap = Pixmap::new(width.max(1), height.max(1))?;
    CpuBackend.render(ops, transform, &mut pixmap);
    Some(pixmap)
}

/// Шейдер краски; картинка читается из общего буфера без копирования.
fn to_shader(paint: &OpPaint) -> Option<Shader<'_>> {
    match paint {
        OpPaint::Solid(color) => Some(Shader::SolidColor(to_sk_color(*color))),
        OpPaint::Image { pixels, transform, opacity, repeat, smooth } => {
            let pixmap = PixmapRef::from_bytes(pixels.data(), pixels.width(), pixels.height())?;
            let spread = if *repeat { SpreadMode::Repeat } else { SpreadMode::Pad };
            // Матрица шейдера задаётся в координатах документа; fill_path добавит вид сам.
            Some(Pattern::new(
                pixmap,
                spread,
                if *smooth { FilterQuality::Bilinear } else { FilterQuality::Nearest },
                *opacity,
                to_sk_transform(*transform),
            ))
        }
        OpPaint::Gradient { radial, start, end, stops } => {
            let sk_stops: Vec<SkStop> = stops.iter().map(|s| SkStop::new(s.offset, to_sk_color(s.color))).collect();
            let (a, b) = (to_sk_point(*start), to_sk_point(*end));
            let shader = if *radial {
                #[allow(clippy::cast_possible_truncation)]
                let radius = start.distance(*end) as f32;
                RadialGradient::new(a, 0.0, a, radius, sk_stops, SpreadMode::Pad, Transform::identity())
            } else {
                LinearGradient::new(a, b, sk_stops, SpreadMode::Pad, Transform::identity())
            };
            // Ось нулевой длины: tiny-skia не строит шейдер — красим последним цветом, как при Pad.
            shader.or_else(|| stops.last().map(|s| Shader::SolidColor(to_sk_color(s.color))))
        }
    }
}

#[allow(clippy::cast_possible_truncation)]
fn to_sk_point(p: kurbo::Point) -> tiny_skia::Point {
    tiny_skia::Point::from_xy(p.x as f32, p.y as f32)
}

fn to_sk_transform(a: Affine) -> Transform {
    // kurbo: x' = a·x + c·y + e, y' = b·x + d·y + f — тот же порядок, что у from_row.
    #[allow(clippy::cast_possible_truncation)]
    let [a, b, c, d, e, f] = a.as_coeffs().map(|v| v as f32);
    Transform::from_row(a, b, c, d, e, f)
}

#[allow(clippy::cast_possible_truncation)]
fn to_sk_path(path: &BezPath) -> Option<Path> {
    let mut pb = PathBuilder::new();
    let p = |pt: kurbo::Point| (pt.x as f32, pt.y as f32);
    for el in path.elements() {
        match *el {
            PathEl::MoveTo(a) => {
                let (x, y) = p(a);
                pb.move_to(x, y);
            }
            PathEl::LineTo(a) => {
                let (x, y) = p(a);
                pb.line_to(x, y);
            }
            PathEl::QuadTo(a, b) => {
                let ((x1, y1), (x, y)) = (p(a), p(b));
                pb.quad_to(x1, y1, x, y);
            }
            PathEl::CurveTo(a, b, c) => {
                let ((x1, y1), (x2, y2), (x, y)) = (p(a), p(b), p(c));
                pb.cubic_to(x1, y1, x2, y2, x, y);
            }
            PathEl::ClosePath => pb.close(),
        }
    }
    pb.finish()
}

fn to_sk_color(c: Rgba) -> Color {
    Color::from_rgba(c.r, c.g, c.b, c.a).unwrap_or(Color::TRANSPARENT)
}

const fn map_rule(rule: FillRule) -> SkFillRule {
    match rule {
        FillRule::NonZero => SkFillRule::Winding,
        FillRule::EvenOdd => SkFillRule::EvenOdd,
    }
}

const fn map_blend(blend: BlendMode) -> tiny_skia::BlendMode {
    use tiny_skia::BlendMode as Sk;
    match blend {
        BlendMode::Normal => Sk::SourceOver,
        BlendMode::Multiply => Sk::Multiply,
        BlendMode::Screen => Sk::Screen,
        BlendMode::Overlay => Sk::Overlay,
        BlendMode::Darken => Sk::Darken,
        BlendMode::Lighten => Sk::Lighten,
        BlendMode::ColorDodge => Sk::ColorDodge,
        BlendMode::ColorBurn => Sk::ColorBurn,
        BlendMode::HardLight => Sk::HardLight,
        BlendMode::SoftLight => Sk::SoftLight,
        BlendMode::Difference => Sk::Difference,
        BlendMode::Exclusion => Sk::Exclusion,
        BlendMode::Hue => Sk::Hue,
        BlendMode::Saturation => Sk::Saturation,
        BlendMode::Color => Sk::Color,
        BlendMode::Luminosity => Sk::Luminosity,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use kurbo::{Rect, Shape};

    fn fill(rect: Rect, color: Rgba) -> DrawOp {
        DrawOp::solid(rect.to_path(0.1), FillRule::NonZero, color)
    }

    #[test]
    fn image_paint_repeats_texture() {
        // Картинка 2×1: красный и синий пиксель, масштаб 5 и повтор.
        let px = ud_model::Pixels::new(2, 1, vec![255, 0, 0, 255, 0, 0, 255, 255]).unwrap();
        let paint =
            OpPaint::Image { pixels: px, transform: Affine::scale(5.0), opacity: 1.0, repeat: true, smooth: true };
        let ops = [DrawOp::Fill { path: Rect::new(0.0, 0.0, 40.0, 10.0).to_path(0.1), rule: FillRule::NonZero, paint }];
        let out = render_to_pixmap(&ops, 40, 10, Affine::IDENTITY).unwrap();
        assert_eq!(out.pixel(2, 5).unwrap().red(), 255);
        assert_eq!(out.pixel(7, 5).unwrap().blue(), 255);
        assert_eq!(out.pixel(22, 5).unwrap().red(), 255, "повтор через 10 пикселей");
    }

    #[test]
    fn cylinder_gradient_is_light_in_the_middle() {
        use ud_model::{Gradient, GradientKind, Paint};
        let rect = Rect::new(0.0, 0.0, 100.0, 10.0);
        let g = Gradient::fit(GradientKind::Cylinder, Gradient::two_stops(Rgba::BLACK, Rgba::WHITE), rect, 0.0);
        let style = ud_model::Style { fill: Some(Paint::Gradient(g)), stroke: None, ..ud_model::Style::default() };
        let mut ops = Vec::new();
        ud_scene::push_shape(&rect.to_path(0.1), &style, None, 1.0, &(), &mut ops);
        let out = render_to_pixmap(&ops, 100, 10, Affine::IDENTITY).unwrap();
        let red = |x| out.pixel(x, 5).unwrap().red();
        assert!(red(1) < 10 && red(98) < 10, "края тёмные: {} {}", red(1), red(98));
        assert!(red(50) > 245, "середина светлая: {}", red(50));
        assert!(red(25) > 100 && red(25) < 160, "между ними — полутон: {}", red(25));
    }

    #[test]
    fn fills_rect_with_transform() {
        let ops = [fill(Rect::new(0.0, 0.0, 5.0, 5.0), Rgba::new(1.0, 0.0, 0.0, 1.0))];
        let px = render_to_pixmap(&ops, 20, 20, Affine::scale(2.0)).unwrap();
        assert_eq!(px.pixel(5, 5).unwrap().red(), 255);
        assert_eq!(px.pixel(15, 15).unwrap().alpha(), 0);
    }

    #[test]
    fn layer_effects_apply_before_opacity() {
        use ud_model::EffectKind;
        let invert_red = Effect::new(EffectKind::HueSaturation { hue: 120.0, saturation: 0.0, lightness: 0.0 });
        let ops = [
            DrawOp::PushLayer { blend: BlendMode::Normal, opacity: 1.0, effects: vec![invert_red] },
            fill(Rect::new(0.0, 0.0, 10.0, 10.0), Rgba::new(1.0, 0.0, 0.0, 1.0)),
            DrawOp::PopLayer,
        ];
        let px = render_to_pixmap(&ops, 10, 10, Affine::IDENTITY).unwrap();
        let p = px.pixel(5, 5).unwrap();
        assert_eq!((p.red(), p.green(), p.blue()), (0, 255, 0));
    }

    #[test]
    fn layer_opacity_applies_once() {
        let ops = [
            DrawOp::PushLayer { blend: BlendMode::Normal, opacity: 0.5, effects: Vec::new() },
            fill(Rect::new(0.0, 0.0, 10.0, 10.0), Rgba::BLACK),
            fill(Rect::new(0.0, 0.0, 10.0, 10.0), Rgba::BLACK),
            DrawOp::PopLayer,
        ];
        let px = render_to_pixmap(&ops, 10, 10, Affine::IDENTITY).unwrap();
        let a = px.pixel(5, 5).unwrap().alpha();
        assert!((126..=129).contains(&a), "alpha = {a}");
    }
}
