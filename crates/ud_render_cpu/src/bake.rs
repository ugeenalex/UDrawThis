//! Запекание слоёв с эффектами для бэкенда без попиксельной обработки (vello).
//!
//! Слой с эффектами рисуется на CPU в картинку, к ней применяются эффекты, и в сцену
//! вместо слоя попадает одна заливка этой картинкой. Режим наложения и прозрачность
//! слоя остаются за GPU. Картинка — в родном размере документа (1 px = 1 пиксель), при
//! зуме увеличивается пикселями: зум и сдвиг холста эффекты не пересчитывают. Картинки
//! кэшируются: правка другого слоя не пересчитывает эффект.

use crate::{CpuBackend, LayerFrame, apply_effects, compose, silhouette};
use kurbo::{Affine, Rect, Shape};
use tiny_skia::Pixmap;
use ud_model::{BlendMode, FillRule, Pixels};
use ud_scene::{DrawOp, OpPaint, RenderBackend, bounds};

/// Запас вокруг рисунка в пикселях: сглаживание краёв выходит за габариты путей.
const MARGIN_PX: f64 = 2.0;
/// Наибольшая сторона картинки: крупнее — масштаб запекания уменьшается.
const MAX_SIDE: f64 = 3072.0;
/// Все картинки кадра вместе, пиксели. Vello кладёт картинки в одну текстуру не больше
/// 8192×8192; не поместившиеся не рисуются, поэтому берём с запасом на раскладку.
const BUDGET_PX: f64 = 16.0 * 1024.0 * 1024.0;

/// Масштаб запекания и область документа.
type Plan = (f64, Rect);

#[derive(Default)]
pub struct EffectBaker {
    cache: Vec<Entry>,
}

struct Entry {
    /// Слой целиком, от `PushLayer` до `PopLayer`.
    group: Vec<DrawOp>,
    /// Масштаб запекания и область в документе — ключ кэша.
    scale: f64,
    area: Rect,
    /// Что под слоем — только у слоя с размытием фона, иначе пусто.
    below: Vec<DrawOp>,
    baked: Option<Baked>,
    used: bool,
}

#[derive(Clone)]
struct Baked {
    pixels: Pixels,
    /// Левый верхний угол картинки в документе.
    origin: (f64, f64),
    /// Пикселей картинки на единицу документа.
    scale: f64,
    /// Картинка уже сведена с фоном (размытие фона): рисуется как есть, без режима
    /// наложения и прозрачности слоя.
    composed: bool,
}

impl EffectBaker {
    /// Сцена, где каждый слой с эффектами (внешний; вложенные считаются вместе с ним)
    /// заменён готовой картинкой. `transform` и `size` — как у вызова бэкенда.
    pub fn bake(&mut self, ops: &[DrawOp], transform: Affine, size: [u32; 2]) -> Vec<DrawOp> {
        if !ops.iter().any(has_effects) {
            self.cache.clear();
            return ops.to_vec();
        }
        self.cache.iter_mut().for_each(|e| e.used = false);
        // слои с эффектами и их планы; не помещаются в бюджет — у самого крупного масштаб
        // вдвое меньше, пока не поместятся
        let mut groups: Vec<(usize, usize, Option<Plan>)> = Vec::new();
        let mut i = 0;
        while i < ops.len() {
            if has_effects(&ops[i]) {
                let end = matching_pop(ops, i);
                groups.push((i, end, plan(&ops[i..=end.min(ops.len() - 1)], transform, size)));
                i = end + 1;
            } else {
                i += 1;
            }
        }
        let pixels = |p: &Option<Plan>| p.map_or(0.0, |(s, a)| a.width() * a.height() * s * s);
        while groups.iter().map(|g| pixels(&g.2)).sum::<f64>() > BUDGET_PX {
            let Some(big) = groups.iter_mut().max_by(|a, b| pixels(&a.2).total_cmp(&pixels(&b.2))) else { break };
            match &mut big.2 {
                Some((scale, _)) if *scale > 1e-3 => *scale /= 2.0,
                _ => break,
            }
        }
        let mut out = Vec::with_capacity(ops.len());
        let mut next = groups.into_iter().peekable();
        let mut i = 0;
        while i < ops.len() {
            let Some(&(start, end, plan)) = next.peek().filter(|g| g.0 == i) else {
                out.push(ops[i].clone());
                i += 1;
                continue;
            };
            next.next();
            let DrawOp::PushLayer { blend, opacity, .. } = &ops[start] else {
                unreachable!("group starts with PushLayer")
            };
            let group = &ops[start..=end.min(ops.len() - 1)];
            let below = if has_backdrop(group) { &ops[enclosing(ops, start)..start] } else { &[][..] };
            let baked = plan.and_then(|(scale, area)| self.baked(group, below, scale, area));
            if let Some(baked) = baked {
                let isolated = !baked.composed && (*blend != BlendMode::Normal || *opacity < 1.0);
                if isolated {
                    out.push(DrawOp::PushLayer { blend: *blend, opacity: *opacity, effects: Vec::new() });
                }
                out.push(image_fill(baked));
                if isolated {
                    out.push(DrawOp::PopLayer);
                }
            }
            i = end + 1;
        }
        self.cache.retain(|e| e.used);
        out
    }

    fn baked(&mut self, group: &[DrawOp], below: &[DrawOp], scale: f64, area: Rect) -> Option<Baked> {
        if let Some(entry) = self
            .cache
            .iter_mut()
            .find(|e| !e.used && e.scale == scale && e.area == area && e.group == group && e.below == below)
        {
            entry.used = true;
            return entry.baked.clone();
        }
        let baked = render_group(group, below, scale, area);
        self.cache.push(Entry {
            group: group.to_vec(),
            scale,
            area,
            below: below.to_vec(),
            baked: baked.clone(),
            used: true,
        });
        baked
    }
}

/// Масштаб запекания и область документа: эффекты считаются один раз в родном размере
/// документа (1 пиксель картинки = 1 px), по всем габаритам слоя с вылетом эффектов. При
/// зуме картинка увеличивается пикселями — зум и сдвиг холста её не пересчитывают.
/// Огромный слой — меньше, чтобы сторона не выходила за `MAX_SIDE`.
fn plan(group: &[DrawOp], _transform: Affine, _size: [u32; 2]) -> Option<Plan> {
    let DrawOp::PushLayer { effects, .. } = group.first()? else { return None };
    let margin = ud_model::effects_margin(effects);
    let area = bounds(inner_ops(group))?.inflate(margin, margin);
    if area.width() <= 0.0 || area.height() <= 0.0 {
        return None;
    }
    let mut scale = 1.0;
    while area.width().max(area.height()) * scale > MAX_SIDE && scale > 1e-3 {
        scale /= 2.0;
    }
    Some((scale, area))
}

fn inner_ops(group: &[DrawOp]) -> &[DrawOp] {
    match group.last() {
        Some(DrawOp::PopLayer) if group.len() >= 2 => &group[1..group.len() - 1],
        _ => &group[1..],
    }
}

/// У слоя включено размытие фона: картинке нужно то, что под ним.
fn has_backdrop(group: &[DrawOp]) -> bool {
    matches!(group.first(), Some(DrawOp::PushLayer { effects, .. })
        if effects.iter().any(|e| e.is_active() && matches!(e.kind, ud_model::EffectKind::BackdropBlur { .. })))
}

/// Начало содержимого ближайшего открытого слоя вокруг `at`: фон слоя — то, что нарисовано
/// до него в том же слое.
fn enclosing(ops: &[DrawOp], at: usize) -> usize {
    let mut depth = 0usize;
    for i in (0..at).rev() {
        match ops[i] {
            DrawOp::PopLayer => depth += 1,
            DrawOp::PushLayer { .. } | DrawOp::PushMask if depth == 0 => return i + 1,
            DrawOp::PushLayer { .. } | DrawOp::PushMask => depth -= 1,
            DrawOp::Fill { .. } => {}
        }
    }
    0
}

fn has_effects(op: &DrawOp) -> bool {
    matches!(op, DrawOp::PushLayer { effects, .. } if !effects.is_empty())
}

/// Индекс `PopLayer`, закрывающего слой на `start`; без пары — последний индекс.
fn matching_pop(ops: &[DrawOp], start: usize) -> usize {
    let mut depth = 0usize;
    for (i, op) in ops.iter().enumerate().skip(start) {
        match op {
            DrawOp::PushLayer { .. } | DrawOp::PushMask => depth += 1,
            DrawOp::PopLayer => {
                depth -= 1;
                if depth == 0 {
                    return i;
                }
            }
            DrawOp::Fill { .. } => {}
        }
    }
    ops.len() - 1
}

/// Рисует содержимое слоя в картинку области `area` документа с масштабом `scale` и
/// применяет эффекты.
fn render_group(group: &[DrawOp], below: &[DrawOp], scale: f64, area: Rect) -> Option<Baked> {
    let DrawOp::PushLayer { blend, opacity, effects } = group.first()? else { return None };
    let inner = inner_ops(group);
    let px =
        Rect::new(area.x0 * scale, area.y0 * scale, area.x1 * scale, area.y1 * scale).inflate(MARGIN_PX, MARGIN_PX);
    let px = Rect::new(px.x0.floor(), px.y0.floor(), px.x1.ceil(), px.y1.ceil());
    if px.width() < 1.0 || px.height() < 1.0 {
        return None;
    }
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let (w, h) = (px.width() as u32, px.height() as u32);
    let local = Affine::translate((-px.x0, -px.y0)) * Affine::scale(scale);
    let mut pixmap = Pixmap::new(w, h)?;
    CpuBackend.render(inner, local, &mut pixmap);
    let shape = if below.is_empty() { None } else { silhouette(effects, &pixmap, local.inverse()) };
    apply_effects(effects, pixmap.data_mut(), w, local.inverse());
    let origin = (px.x0 / scale, px.y0 / scale);
    if below.is_empty() {
        return Some(Baked { pixels: Pixels::new(w, h, pixmap.take())?, origin, scale, composed: false });
    }
    // Размытие фона: сводим слой с тем, что под ним, как при прямом рендере, и оставляем в
    // картинке ровно добавку к фону. Непрозрачность картинки A = 1 − (1 − M)(1 − L), где M —
    // сила размытия, L — непрозрачность слоя; цвет — итог минус фон × (1 − A). Поверх того же
    // фона она даёт точный итог, а там, где только тень (M = 0), остаётся просто тенью.
    let mut under = Pixmap::new(w, h)?;
    CpuBackend.render(below, local, &mut under);
    let layer = LayerFrame { pixmap, blend: *blend, opacity: *opacity, effects: effects.clone(), mask: false };
    let mut full = under.clone();
    compose(&mut full, &layer, shape.as_ref(), local.inverse());
    let shape = shape?;
    let quads = |p: &Pixmap| p.data().as_chunks::<4>().0.to_vec();
    let peak = quads(&shape).iter().map(|p| p[3]).max().filter(|&p| p > 0)?;
    let unit = |v: u8| f32::from(v) / 255.0;
    let strength = f32::from(peak);
    let mut out = full.clone();
    let sources = quads(&under).into_iter().zip(quads(&shape)).zip(quads(&layer.pixmap));
    for (px, ((back, mask), top)) in out.data_mut().as_chunks_mut::<4>().0.iter_mut().zip(sources) {
        let blurred = f32::from(mask[3]) / strength;
        let keep = (1.0 - blurred.min(1.0)) * (1.0 - unit(top[3]) * opacity.clamp(0.0, 1.0));
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let diff = |total: u8, back: u8, keep: f32| (f32::from(total) - f32::from(back) * keep).round().max(0.0) as u8;
        let alpha = diff(px[3], back[3], keep);
        // доля фона, которую оставит уже округлённая непрозрачность
        let keep = 1.0 - unit(alpha);
        for c in 0..3 {
            px[c] = diff(px[c], back[c], keep).min(alpha);
        }
        px[3] = alpha;
    }
    Some(Baked { pixels: Pixels::new(w, h, out.take())?, origin, scale, composed: true })
}

/// Заливка прямоугольника картинкой; координаты — документа, как у остальных операций.
fn image_fill(baked: Baked) -> DrawOp {
    let to_doc = Affine::translate(baked.origin) * Affine::scale(1.0 / baked.scale);
    let rect = Rect::new(0.0, 0.0, f64::from(baked.pixels.width()), f64::from(baked.pixels.height()));
    DrawOp::Fill {
        path: to_doc * rect.to_path(0.1),
        rule: FillRule::NonZero,
        paint: OpPaint::Image { pixels: baked.pixels, transform: to_doc, opacity: 1.0, repeat: false, smooth: false },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::render_to_pixmap;
    use ud_model::{Effect, EffectKind, Rgba};

    fn scene(effects: Vec<Effect>) -> Vec<DrawOp> {
        vec![
            DrawOp::solid(Rect::new(0.0, 0.0, 40.0, 40.0).to_path(0.1), FillRule::NonZero, Rgba::WHITE),
            DrawOp::PushLayer { blend: BlendMode::Normal, opacity: 1.0, effects },
            DrawOp::solid(
                Rect::new(10.0, 10.0, 20.0, 20.0).to_path(0.1),
                FillRule::NonZero,
                Rgba::new(1.0, 0.0, 0.0, 1.0),
            ),
            DrawOp::PopLayer,
        ]
    }

    #[test]
    fn baked_scene_matches_direct_cpu_render() {
        let fx = vec![Effect::new(EffectKind::HueSaturation { hue: 120.0, saturation: 0.0, lightness: 0.0 })];
        let ops = scene(fx);
        let view = Affine::scale(2.0);
        let mut baker = EffectBaker::default();
        let baked = baker.bake(&ops, view, [80, 80]);
        assert!(!baked.iter().any(has_effects));
        let direct = render_to_pixmap(&ops, 80, 80, view).unwrap();
        let via_image = render_to_pixmap(&baked, 80, 80, view).unwrap();
        for (x, y) in [(30, 30), (5, 5), (21, 21), (39, 39)] {
            assert_eq!(direct.pixel(x, y), via_image.pixel(x, y), "пиксель {x},{y}");
        }
        assert_eq!(via_image.pixel(30, 30).unwrap().green(), 255);
    }

    #[test]
    fn cache_reuses_unchanged_layer() {
        let ops = scene(vec![Effect::new(EffectKind::Noise {
            amount: 30.0,
            distribution: ud_model::NoiseDistribution::Uniform,
            monochromatic: false,
            seed: 1,
        })]);
        let mut baker = EffectBaker::default();
        let key = |ops: &[DrawOp]| {
            ops.iter()
                .find_map(|op| match op {
                    DrawOp::Fill { paint: OpPaint::Image { pixels, .. }, .. } => Some(pixels.key()),
                    _ => None,
                })
                .unwrap()
        };
        let first = key(&baker.bake(&ops, Affine::IDENTITY, [40, 40]));
        assert_eq!(first, key(&baker.bake(&ops, Affine::IDENTITY, [40, 40])));
        // native size: zoom and pan reuse the image
        assert_eq!(first, key(&baker.bake(&ops, Affine::scale(0.5), [40, 40])));
        assert_eq!(first, key(&baker.bake(&ops, Affine::translate((7.0, -3.0)) * Affine::scale(4.0), [40, 40])));
        assert_eq!(baker.cache.len(), 1, "old images are evicted");
    }

    #[test]
    fn deep_zoom_keeps_every_layer_within_budget() {
        let blur = vec![Effect::new(EffectKind::Blur { radius: 4.0 })];
        let mut ops = Vec::new();
        for _ in 0..20 {
            ops.push(DrawOp::PushLayer { blend: BlendMode::Normal, opacity: 1.0, effects: blur.clone() });
            ops.push(DrawOp::solid(Rect::new(0.0, 0.0, 500.0, 500.0).to_path(0.1), FillRule::NonZero, Rgba::WHITE));
            ops.push(DrawOp::PopLayer);
        }
        let mut baker = EffectBaker::default();
        let baked = baker.bake(&ops, Affine::scale(8.0), [1400, 800]);
        let images: Vec<f64> = baked
            .iter()
            .filter_map(|op| match op {
                DrawOp::Fill { paint: OpPaint::Image { pixels, .. }, .. } => {
                    Some(f64::from(pixels.width()) * f64::from(pixels.height()))
                }
                _ => None,
            })
            .collect();
        assert_eq!(images.len(), 20, "every layer is drawn");
        assert!(images.iter().sum::<f64>() <= BUDGET_PX * 1.05, "images fit the atlas budget");
    }

    #[test]
    fn backdrop_blur_bakes_like_direct_render() {
        // полосы фона и полупрозрачный квадрат над ними с размытием фона
        let mut ops = Vec::new();
        for i in 0..10 {
            let color = if i % 2 == 0 { Rgba::WHITE } else { Rgba::new(0.0, 0.0, 0.0, 1.0) };
            let x = f64::from(i) * 4.0;
            ops.push(DrawOp::solid(Rect::new(x, 0.0, x + 4.0, 40.0).to_path(0.1), FillRule::NonZero, color));
        }
        ops.push(DrawOp::PushLayer {
            blend: BlendMode::Normal,
            opacity: 1.0,
            effects: vec![Effect::new(EffectKind::BackdropBlur { radius: 6.0 })],
        });
        ops.push(DrawOp::solid(
            Rect::new(10.0, 10.0, 30.0, 30.0).to_path(0.1),
            FillRule::NonZero,
            Rgba::new(1.0, 1.0, 1.0, 0.2),
        ));
        ops.push(DrawOp::PopLayer);
        let direct = render_to_pixmap(&ops, 40, 40, Affine::IDENTITY).unwrap();
        let mut baker = EffectBaker::default();
        let baked = baker.bake(&ops, Affine::IDENTITY, [40, 40]);
        let via_image = render_to_pixmap(&baked, 40, 40, Affine::IDENTITY).unwrap();
        // под квадратом полосы размыты в серое, вне его — резкие
        let g = |p: &Pixmap, x: u32, y: u32| i32::from(p.pixel(x, y).unwrap().red());
        assert!((g(&direct, 20, 20) - g(&direct, 22, 20)).abs() < 40, "stripes blurred under the layer");
        assert_eq!(g(&direct, 2, 2), 255);
        for (x, y) in [(20, 20), (12, 15), (2, 2), (35, 35)] {
            assert!((g(&direct, x, y) - g(&via_image, x, y)).abs() <= 3, "pixel {x},{y}");
        }
    }

    /// Полупрозрачный квадрат с тенью над серым фоном; `backdrop` — с размытием фона.
    fn shadowed(backdrop: bool, blend: BlendMode, opacity: f32) -> Vec<DrawOp> {
        let shadow = EffectKind::Shadow { color: Rgba::BLACK, opacity: 60.0, angle: 90.0, distance: 8.0, blur: 8.0 };
        let mut effects = vec![Effect::new(shadow)];
        if backdrop {
            effects.insert(0, Effect::new(EffectKind::BackdropBlur { radius: 6.0 }));
        }
        let gray = Rgba::new(0.7, 0.7, 0.7, 1.0);
        vec![
            DrawOp::solid(Rect::new(0.0, 0.0, 80.0, 80.0).to_path(0.1), FillRule::NonZero, gray),
            DrawOp::PushLayer { blend, opacity, effects },
            DrawOp::solid(
                Rect::new(20.0, 20.0, 60.0, 60.0).to_path(0.1),
                FillRule::NonZero,
                Rgba::new(0.4, 0.3, 0.9, 0.8),
            ),
            DrawOp::PopLayer,
        ]
    }

    fn max_diff(a: &Pixmap, b: &Pixmap) -> u8 {
        a.data().iter().zip(b.data()).map(|(a, b)| a.abs_diff(*b)).max().unwrap()
    }

    #[test]
    fn backdrop_blur_keeps_own_shadow() {
        // на ровном фоне размытие фона ничего не меняет — значит, и тень должна остаться той же
        for (blend, opacity) in [(BlendMode::Normal, 1.0), (BlendMode::Normal, 0.5), (BlendMode::Multiply, 0.7)] {
            let plain = render_to_pixmap(&shadowed(false, blend, opacity), 80, 80, Affine::IDENTITY).unwrap();
            let ops = shadowed(true, blend, opacity);
            let direct = render_to_pixmap(&ops, 80, 80, Affine::IDENTITY).unwrap();
            assert!(max_diff(&plain, &direct) <= 1, "direct render: {}", max_diff(&plain, &direct));
            let baked = EffectBaker::default().bake(&ops, Affine::IDENTITY, [80, 80]);
            let via_image = render_to_pixmap(&baked, 80, 80, Affine::IDENTITY).unwrap();
            assert!(max_diff(&plain, &via_image) <= 2, "baked image: {}", max_diff(&plain, &via_image));
            assert!(plain.pixel(40, 64).unwrap().red() < 150, "shadow is visible below the square");
        }
    }

    #[test]
    fn backdrop_blur_works_inside_folder_layer() {
        // тот же слой внутри папки со своей прозрачностью
        let mut ops = vec![DrawOp::PushLayer { blend: BlendMode::Normal, opacity: 0.9, effects: Vec::new() }];
        ops.extend(shadowed(true, BlendMode::Normal, 1.0));
        ops.push(DrawOp::PopLayer);
        let direct = render_to_pixmap(&ops, 80, 80, Affine::IDENTITY).unwrap();
        let baked = EffectBaker::default().bake(&ops, Affine::IDENTITY, [80, 80]);
        let via_image = render_to_pixmap(&baked, 80, 80, Affine::IDENTITY).unwrap();
        assert!(max_diff(&direct, &via_image) <= 2, "difference {}", max_diff(&direct, &via_image));
    }
}
