//! Запекание слоёв с эффектами для бэкенда без попиксельной обработки (vello).
//!
//! Слой с эффектами рисуется на CPU в картинку, к ней применяются эффекты, и в сцену
//! вместо слоя попадает одна заливка этой картинкой. Режим наложения и прозрачность
//! слоя остаются за GPU. Картинка — в координатах документа: масштаб округлён до
//! степени двойки, область — плитками вокруг видимой части. Поэтому сдвиг холста не
//! пересчитывает эффекты совсем, а зум — только при смене шага масштаба. Картинки
//! кэшируются: правка другого слоя не пересчитывает эффект.

use crate::{CpuBackend, apply_effects};
use kurbo::{Affine, Rect, Shape};
use tiny_skia::Pixmap;
use ud_model::{BlendMode, FillRule, Pixels};
use ud_scene::{DrawOp, OpPaint, RenderBackend, bounds};

/// Запас вокруг рисунка в пикселях: сглаживание краёв выходит за габариты путей.
const MARGIN_PX: f64 = 2.0;
/// Сторона плитки области запекания, пиксели картинки.
const TILE_PX: f64 = 512.0;
/// Наибольшая сторона картинки: крупнее — масштаб запекания уменьшается.
const MAX_SIDE: f64 = 4096.0;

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
        let mut out = Vec::with_capacity(ops.len());
        let mut i = 0;
        while i < ops.len() {
            let DrawOp::PushLayer { blend, opacity, effects } = &ops[i] else {
                out.push(ops[i].clone());
                i += 1;
                continue;
            };
            if effects.is_empty() {
                out.push(ops[i].clone());
                i += 1;
                continue;
            }
            let end = matching_pop(ops, i);
            let baked = self.baked(&ops[i..=end.min(ops.len() - 1)], transform, size);
            if let Some(baked) = baked {
                let isolated = *blend != BlendMode::Normal || *opacity < 1.0;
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

    fn baked(&mut self, group: &[DrawOp], transform: Affine, size: [u32; 2]) -> Option<Baked> {
        let (scale, area) = plan(group, transform, size)?;
        if let Some(entry) =
            self.cache.iter_mut().find(|e| !e.used && e.scale == scale && e.area == area && e.group == group)
        {
            entry.used = true;
            return entry.baked.clone();
        }
        let baked = render_group(group, scale, area);
        self.cache.push(Entry { group: group.to_vec(), scale, area, baked: baked.clone(), used: true });
        baked
    }
}

/// Масштаб запекания (степень двойки не меньше масштаба вида) и область документа: габариты
/// слоя с вылетом эффектов, обрезанные плитками, что покрывают видимую часть с запасом.
fn plan(group: &[DrawOp], transform: Affine, size: [u32; 2]) -> Option<(f64, Rect)> {
    let DrawOp::PushLayer { effects, .. } = group.first()? else { return None };
    let inner = inner_ops(group);
    let margin = ud_model::effects_margin(effects);
    let content = bounds(inner)?.inflate(margin, margin);
    let view_scale = transform.determinant().abs().sqrt().max(1e-6);
    let mut scale = 2f64.powi(view_scale.log2().ceil().clamp(-12.0, 6.0) as i32);
    let screen = Rect::new(0.0, 0.0, f64::from(size[0]), f64::from(size[1]));
    let visible = transform.inverse().transform_rect_bbox(screen);
    loop {
        // плитки в документе: сдвиг внутри плитки область не меняет
        let tile = TILE_PX / scale;
        let pad = visible.width().max(visible.height()) * 0.25;
        let want = visible.inflate(pad, pad);
        let snapped = Rect::new(
            (want.x0 / tile).floor() * tile,
            (want.y0 / tile).floor() * tile,
            (want.x1 / tile).ceil() * tile,
            (want.y1 / tile).ceil() * tile,
        );
        let area = content.intersect(snapped);
        if area.width() <= 0.0 || area.height() <= 0.0 {
            return None;
        }
        if area.width().max(area.height()) * scale <= MAX_SIDE || scale <= 1e-3 {
            return Some((scale, area));
        }
        scale /= 2.0;
    }
}

fn inner_ops(group: &[DrawOp]) -> &[DrawOp] {
    match group.last() {
        Some(DrawOp::PopLayer) if group.len() >= 2 => &group[1..group.len() - 1],
        _ => &group[1..],
    }
}

fn has_effects(op: &DrawOp) -> bool {
    matches!(op, DrawOp::PushLayer { effects, .. } if !effects.is_empty())
}

/// Индекс `PopLayer`, закрывающего слой на `start`; без пары — последний индекс.
fn matching_pop(ops: &[DrawOp], start: usize) -> usize {
    let mut depth = 0usize;
    for (i, op) in ops.iter().enumerate().skip(start) {
        match op {
            DrawOp::PushLayer { .. } => depth += 1,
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
fn render_group(group: &[DrawOp], scale: f64, area: Rect) -> Option<Baked> {
    let DrawOp::PushLayer { effects, .. } = group.first()? else { return None };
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
    apply_effects(effects, pixmap.data_mut(), w, local.inverse());
    Some(Baked { pixels: Pixels::new(w, h, pixmap.take())?, origin: (px.x0 / scale, px.y0 / scale), scale })
}

/// Заливка прямоугольника картинкой; координаты — документа, как у остальных операций.
fn image_fill(baked: Baked) -> DrawOp {
    let to_doc = Affine::translate(baked.origin) * Affine::scale(1.0 / baked.scale);
    let rect = Rect::new(0.0, 0.0, f64::from(baked.pixels.width()), f64::from(baked.pixels.height()));
    DrawOp::Fill {
        path: to_doc * rect.to_path(0.1),
        rule: FillRule::NonZero,
        paint: OpPaint::Image { pixels: baked.pixels, transform: to_doc, opacity: 1.0, repeat: false },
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
        assert_ne!(first, key(&baker.bake(&ops, Affine::scale(0.5), [40, 40])));
        assert_eq!(baker.cache.len(), 1, "old images are evicted");
        // pan and zoom within one power-of-two step reuse the image
        let half = key(&baker.bake(&ops, Affine::scale(0.5), [40, 40]));
        assert_eq!(half, key(&baker.bake(&ops, Affine::translate((7.0, -3.0)) * Affine::scale(0.5), [40, 40])));
        assert_eq!(half, key(&baker.bake(&ops, Affine::scale(0.4), [40, 40])));
    }
}
