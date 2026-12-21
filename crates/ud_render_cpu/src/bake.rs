//! Запекание слоёв с эффектами для бэкенда без попиксельной обработки (vello).
//!
//! Слой с эффектами рисуется на CPU в картинку размером со свою видимую
//! часть, к ней применяются эффекты, и в сцену вместо слоя попадает одна
//! заливка этой картинкой. Режим наложения и прозрачность слоя остаются
//! за GPU. Картинки кэшируются: правка другого слоя не пересчитывает эффект.

use crate::{CpuBackend, apply_effects};
use kurbo::{Affine, Rect, Shape};
use tiny_skia::Pixmap;
use ud_model::{BlendMode, FillRule, Pixels};
use ud_scene::{DrawOp, OpPaint, RenderBackend, bounds};

/// Запас вокруг рисунка в пикселях: сглаживание краёв выходит за габариты путей.
const MARGIN_PX: f64 = 2.0;

#[derive(Default)]
pub struct EffectBaker {
    cache: Vec<Entry>,
}

struct Entry {
    /// Слой целиком, от `PushLayer` до `PopLayer`.
    group: Vec<DrawOp>,
    transform: Affine,
    size: [u32; 2],
    baked: Option<Baked>,
    used: bool,
}

#[derive(Clone)]
struct Baked {
    pixels: Pixels,
    /// Положение картинки в пикселях цели.
    origin: (f64, f64),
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
                out.push(image_fill(baked, transform));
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
        if let Some(entry) =
            self.cache.iter_mut().find(|e| !e.used && e.transform == transform && e.size == size && e.group == group)
        {
            entry.used = true;
            return entry.baked.clone();
        }
        let baked = render_group(group, transform, size);
        self.cache.push(Entry { group: group.to_vec(), transform, size, baked: baked.clone(), used: true });
        baked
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

/// Рисует содержимое слоя в картинку по его видимой части и применяет эффекты.
fn render_group(group: &[DrawOp], transform: Affine, size: [u32; 2]) -> Option<Baked> {
    let DrawOp::PushLayer { effects, .. } = group.first()? else { return None };
    let inner = match group.last() {
        Some(DrawOp::PopLayer) if group.len() >= 2 => &group[1..group.len() - 1],
        _ => &group[1..],
    };
    let screen = Rect::new(0.0, 0.0, f64::from(size[0]), f64::from(size[1]));
    // размытие и тень рисуют за краем содержимого — область шире на их вылет
    let margin = ud_model::effects_margin(effects);
    let content = bounds(inner)?.inflate(margin, margin);
    let area = transform.transform_rect_bbox(content).inflate(MARGIN_PX, MARGIN_PX).intersect(screen);
    let area = Rect::new(area.x0.floor(), area.y0.floor(), area.x1.ceil(), area.y1.ceil());
    if area.width() < 1.0 || area.height() < 1.0 {
        return None;
    }
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let (w, h) = (area.width() as u32, area.height() as u32);
    let local = Affine::translate((-area.x0, -area.y0)) * transform;
    let mut pixmap = Pixmap::new(w, h)?;
    CpuBackend.render(inner, local, &mut pixmap);
    apply_effects(effects, pixmap.data_mut(), w, local.inverse());
    Some(Baked { pixels: Pixels::new(w, h, pixmap.take())?, origin: (area.x0, area.y0) })
}

/// Заливка прямоугольника картинкой; координаты — документа, как у остальных операций.
fn image_fill(baked: Baked, transform: Affine) -> DrawOp {
    let to_doc = transform.inverse() * Affine::translate(baked.origin);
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
        assert_eq!(baker.cache.len(), 1, "старые картинки вытесняются");
    }
}
