//! Попиксельные эффекты слоёв над буфером RGBA8 с премультиплицированной альфой.
//!
//! Цвет обрабатывается в sRGB (как в Photoshop), прозрачность не меняется.
//! Шум привязан к пикселям документа, а не экрана: при прокрутке зерно не
//! «кипит», а на экспорте совпадает с холстом.

use kurbo::{Affine, Point};
use std::num::NonZeroUsize;
use ud_model::{Effect, EffectKind, NoiseDistribution};

/// Меньше этого числа пикселей поток не окупается.
const PARALLEL_MIN_PIXELS: usize = 1 << 16;
/// Точек в таблице яркости/контраста: точнее 8 бит канала.
const LUT_SIZE: usize = 1024;

/// Применяет `effects` по порядку к буферу `width × (data.len() / 4 / width)`.
/// `to_doc` переводит координаты пикселя буфера в координаты документа.
pub fn apply_effects(effects: &[Effect], data: &mut [u8], width: u32, to_doc: Affine) {
    if width == 0 {
        return;
    }
    // попиксельные эффекты идут пачками, размытие и тень — между ними, по порядку списка
    let mut run: Vec<Stage> = Vec::new();
    for effect in effects.iter().filter(|e| e.is_active()) {
        match Stage::new(effect.kind) {
            Some(stage) => run.push(stage),
            None => {
                apply_stages(&std::mem::take(&mut run), data, width, to_doc);
                crate::spatial::apply(effect.kind.clamped(), data, width, to_doc);
            }
        }
    }
    apply_stages(&run, data, width, to_doc);
}

fn apply_stages(stages: &[Stage], data: &mut [u8], width: u32, to_doc: Affine) {
    if stages.is_empty() {
        return;
    }
    let row_bytes = width as usize * 4;
    let rows = data.len() / row_bytes;
    let threads = std::thread::available_parallelism().map_or(1, NonZeroUsize::get);
    if threads == 1 || rows < 2 || data.len() / 4 < PARALLEL_MIN_PIXELS {
        process_rows(stages, data, width, 0, to_doc);
        return;
    }
    let rows_per_chunk = rows.div_ceil(threads);
    std::thread::scope(|scope| {
        for (i, chunk) in data.chunks_mut(rows_per_chunk * row_bytes).enumerate() {
            scope.spawn(move || process_rows(stages, chunk, width, i * rows_per_chunk, to_doc));
        }
    });
}

fn process_rows(stages: &[Stage], data: &mut [u8], width: u32, first_row: usize, to_doc: Affine) {
    let w = width as usize;
    for (i, px) in data.as_chunks_mut::<4>().0.iter_mut().enumerate() {
        let a = px[3];
        if a == 0 {
            continue;
        }
        let alpha = f32::from(a) / 255.0;
        let mut rgb = [px[0], px[1], px[2]].map(|v| (f32::from(v) / 255.0 / alpha).min(1.0));
        #[allow(clippy::cast_precision_loss)]
        let center = Point::new((i % w) as f64 + 0.5, (first_row + i / w) as f64 + 0.5);
        let cell = DocPixel::at(to_doc * center);
        for stage in stages {
            stage.apply(&mut rgb, cell);
        }
        // Значения уже в 0..=255, приведение безопасно.
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let q = |v: f32| (v.clamp(0.0, 1.0) * alpha * 255.0).round() as u8;
        px[0] = q(rgb[0]);
        px[1] = q(rgb[1]);
        px[2] = q(rgb[2]);
    }
}

/// Пиксель документа, в который попал пиксель буфера.
#[derive(Clone, Copy)]
struct DocPixel {
    x: i32,
    y: i32,
}

impl DocPixel {
    #[allow(clippy::cast_possible_truncation)]
    fn at(p: Point) -> Self {
        Self { x: p.x.floor() as i32, y: p.y.floor() as i32 }
    }
}

/// Эффект с заранее посчитанными коэффициентами.
enum Stage {
    HueSaturation {
        /// Сдвиг тона в шестых долях круга.
        hue: f32,
        /// Множитель отклонения от серого: 0 — серый, 2 — вдвое насыщеннее.
        saturation: f32,
        lightness: f32,
    },
    /// Яркость и контраст — одна кривая для всех каналов.
    Curve(Box<[f32; LUT_SIZE + 1]>),
    Noise {
        amount: f32,
        gaussian: bool,
        monochromatic: bool,
        seed: u32,
    },
}

impl Stage {
    /// `None` — эффект не попиксельный (размытие, тень): он считается в `spatial`.
    fn new(kind: EffectKind) -> Option<Self> {
        Some(match kind.clamped() {
            EffectKind::HueSaturation { hue, saturation, lightness } => Self::HueSaturation {
                hue: hue / 60.0,
                saturation: 1.0 + saturation / 100.0,
                lightness: lightness / 100.0,
            },
            EffectKind::BrightnessContrast { brightness, contrast } => {
                Self::Curve(curve(brightness / 100.0, contrast / 100.0))
            }
            EffectKind::Noise { amount, distribution, monochromatic, seed } => Self::Noise {
                amount: amount / 100.0,
                gaussian: distribution == NoiseDistribution::Gaussian,
                monochromatic,
                seed,
            },
            EffectKind::Blur { .. } | EffectKind::BackdropBlur { .. } | EffectKind::Shadow { .. } => return None,
        })
    }

    fn apply(&self, rgb: &mut [f32; 3], cell: DocPixel) {
        match self {
            &Self::HueSaturation { hue, saturation, lightness } => {
                if hue != 0.0 {
                    shift_hue(rgb, hue);
                }
                if saturation != 1.0 {
                    let luma = luma(*rgb);
                    for c in rgb.iter_mut() {
                        *c = (luma + (*c - luma) * saturation).clamp(0.0, 1.0);
                    }
                }
                if lightness > 0.0 {
                    rgb.iter_mut().for_each(|c| *c += (1.0 - *c) * lightness);
                } else if lightness < 0.0 {
                    rgb.iter_mut().for_each(|c| *c *= 1.0 + lightness);
                }
            }
            Self::Curve(lut) => {
                #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss, clippy::cast_precision_loss)]
                rgb.iter_mut().for_each(|c| *c = lut[(c.clamp(0.0, 1.0) * LUT_SIZE as f32).round() as usize]);
            }
            &Self::Noise { amount, gaussian, monochromatic, seed } => {
                let sample = |channel: u32| {
                    let h = hash(cell.x, cell.y, seed.wrapping_add(channel.wrapping_mul(0x9E37_79B9)));
                    if gaussian { gaussian_sample(h) * 0.5 } else { uniform_sample(h) * 0.5 }
                };
                if monochromatic {
                    let d = sample(0) * amount;
                    rgb.iter_mut().for_each(|c| *c = (*c + d).clamp(0.0, 1.0));
                } else {
                    for (ch, c) in (0u32..).zip(rgb.iter_mut()) {
                        *c = (*c + sample(ch) * amount).clamp(0.0, 1.0);
                    }
                }
            }
        }
    }
}

/// Яркость (−1…1) — гамма-кривая, чёрное и белое остаются на месте;
/// контраст (−1…1) — наклон вокруг середины, от плоского серого до втрое круче.
fn curve(brightness: f32, contrast: f32) -> Box<[f32; LUT_SIZE + 1]> {
    let gamma = (-brightness * 1.5).exp2();
    let slope = if contrast >= 0.0 { 1.0 + contrast * 2.0 } else { 1.0 + contrast };
    let mut lut = Box::new([0.0; LUT_SIZE + 1]);
    for (i, v) in lut.iter_mut().enumerate() {
        #[allow(clippy::cast_precision_loss)]
        let x = i as f32 / LUT_SIZE as f32;
        *v = ((x.powf(gamma) - 0.5) * slope + 0.5).clamp(0.0, 1.0);
    }
    lut
}

/// Яркость по Rec. 709 — насыщенность меняется без сдвига светлоты.
fn luma([r, g, b]: [f32; 3]) -> f32 {
    0.2126 * r + 0.7152 * g + 0.0722 * b
}

/// Поворот тона по шестиграннику HSV: насыщенность и максимум канала сохраняются.
fn shift_hue(rgb: &mut [f32; 3], sixths: f32) {
    let [r, g, b] = *rgb;
    let max = r.max(g).max(b);
    let min = r.min(g).min(b);
    let chroma = max - min;
    if chroma <= f32::EPSILON {
        return;
    }
    let h = if max == r {
        (g - b) / chroma
    } else if max == g {
        (b - r) / chroma + 2.0
    } else {
        (r - g) / chroma + 4.0
    };
    let h = (h + sixths).rem_euclid(6.0);
    let x = chroma * (1.0 - ((h % 2.0) - 1.0).abs());
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let (r, g, b) = match h as u32 {
        0 => (chroma, x, 0.0),
        1 => (x, chroma, 0.0),
        2 => (0.0, chroma, x),
        3 => (0.0, x, chroma),
        4 => (x, 0.0, chroma),
        _ => (chroma, 0.0, x),
    };
    *rgb = [r + min, g + min, b + min];
}

/// Детерминированный хеш координаты пикселя (lowbias32).
const fn hash(x: i32, y: i32, seed: u32) -> u32 {
    #[allow(clippy::cast_sign_loss)]
    let mut h = (x as u32).wrapping_mul(0x8DA6_B343) ^ (y as u32).wrapping_mul(0xD816_3841) ^ seed;
    h ^= h >> 16;
    h = h.wrapping_mul(0x7FEB_352D);
    h ^= h >> 15;
    h = h.wrapping_mul(0x846C_A68B);
    h ^= h >> 16;
    h
}

/// Равномерно в −1…1.
#[allow(clippy::cast_precision_loss)]
fn uniform_sample(h: u32) -> f32 {
    (h >> 8) as f32 / (1u32 << 23) as f32 - 1.0
}

/// Примерно нормальное с σ = 1: сумма четырёх равномерных (байты хеша).
fn gaussian_sample(h: u32) -> f32 {
    let sum: f32 = h.to_le_bytes().iter().map(|&b| f32::from(b) / 255.0).sum();
    // У суммы четырёх U(0, 1) среднее 2 и дисперсия 1/3.
    (sum - 2.0) * 3.0_f32.sqrt()
}

#[cfg(test)]
mod tests {
    use super::*;
    use ud_model::EffectType;

    fn run(kind: EffectKind, px: [u8; 4]) -> [u8; 4] {
        let mut data = px.to_vec();
        apply_effects(&[Effect::new(kind)], &mut data, 1, Affine::IDENTITY);
        [data[0], data[1], data[2], data[3]]
    }

    #[test]
    fn hue_rotates_primaries() {
        let k = EffectKind::HueSaturation { hue: 120.0, saturation: 0.0, lightness: 0.0 };
        assert_eq!(run(k, [255, 0, 0, 255]), [0, 255, 0, 255]);
        let k = EffectKind::HueSaturation { hue: -120.0, saturation: 0.0, lightness: 0.0 };
        assert_eq!(run(k, [255, 0, 0, 255]), [0, 0, 255, 255]);
    }

    #[test]
    fn desaturation_gives_gray_and_keeps_alpha() {
        let k = EffectKind::HueSaturation { hue: 0.0, saturation: -100.0, lightness: 0.0 };
        // Премультиплицированный полупрозрачный красный.
        let [r, g, b, a] = run(k, [128, 0, 0, 128]);
        assert_eq!(a, 128);
        assert!(r == g && g == b, "{r} {g} {b}");
    }

    #[test]
    fn lightness_extremes_are_white_and_black() {
        let up = EffectKind::HueSaturation { hue: 0.0, saturation: 0.0, lightness: 100.0 };
        let down = EffectKind::HueSaturation { hue: 0.0, saturation: 0.0, lightness: -100.0 };
        assert_eq!(run(up, [30, 60, 90, 255]), [255, 255, 255, 255]);
        assert_eq!(run(down, [30, 60, 90, 255]), [0, 0, 0, 255]);
    }

    #[test]
    fn brightness_keeps_black_and_white() {
        let k = EffectKind::BrightnessContrast { brightness: 60.0, contrast: 0.0 };
        assert_eq!(run(k, [0, 255, 0, 255]), [0, 255, 0, 255]);
        let [r, ..] = run(k, [100, 0, 0, 255]);
        assert!(r > 140, "светлее: {r}");
    }

    #[test]
    fn contrast_spreads_from_middle() {
        let more = EffectKind::BrightnessContrast { brightness: 0.0, contrast: 50.0 };
        let [lo, hi, ..] = run(more, [100, 160, 0, 255]);
        assert!(lo < 100 && hi > 160, "{lo} {hi}");
        let flat = EffectKind::BrightnessContrast { brightness: 0.0, contrast: -100.0 };
        let [lo, hi, ..] = run(flat, [0, 255, 0, 255]);
        assert!(lo.abs_diff(128) <= 1 && hi.abs_diff(128) <= 1, "{lo} {hi}");
    }

    #[test]
    fn transparent_pixels_stay_transparent() {
        assert_eq!(run(EffectType::Noise.default_kind(7), [0, 0, 0, 0]), [0, 0, 0, 0]);
    }

    #[test]
    fn noise_is_tied_to_document_pixels() {
        let noise = Effect::new(EffectKind::Noise {
            amount: 50.0,
            distribution: NoiseDistribution::Gaussian,
            monochromatic: true,
            seed: 3,
        });
        let gray = [128u8, 128, 128, 255];
        let mut a: Vec<u8> = gray.repeat(16);
        apply_effects(&[noise], &mut a, 4, Affine::IDENTITY);
        // Монохромный: каналы пикселя равны, пиксели различаются.
        assert!(a.as_chunks::<4>().0.iter().all(|p| p[0] == p[1] && p[1] == p[2]));
        assert!(a.as_chunks::<4>().0.iter().any(|p| p[0] != 128));
        // Буфер, сдвинутый на пиксель документа, видит то же зерно со сдвигом.
        let mut b: Vec<u8> = gray.repeat(16);
        apply_effects(&[noise], &mut b, 4, Affine::translate((1.0, 0.0)));
        assert_eq!(&a[4..8], &b[0..4]);
    }

    #[test]
    fn color_noise_differs_per_channel() {
        let k =
            EffectKind::Noise { amount: 80.0, distribution: NoiseDistribution::Uniform, monochromatic: false, seed: 1 };
        let mut data: Vec<u8> = [128u8, 128, 128, 255].repeat(64);
        apply_effects(&[Effect::new(k)], &mut data, 8, Affine::IDENTITY);
        assert!(data.as_chunks::<4>().0.iter().any(|p| p[0] != p[1] || p[1] != p[2]));
    }

    #[test]
    fn parallel_result_matches_single_thread() {
        let fx = [
            Effect::new(EffectKind::HueSaturation { hue: 40.0, saturation: 20.0, lightness: -10.0 }),
            Effect::new(EffectType::Noise.default_kind(9)),
        ];
        let (w, h) = (300u32, 300u32);
        let src: Vec<u8> = (0..w * h).flat_map(|i| [(i % 251) as u8, (i % 97) as u8, 200, 255]).collect();
        let mut par = src.clone();
        apply_effects(&fx, &mut par, w, Affine::IDENTITY);
        let mut single = src;
        let stages: Vec<Stage> = fx.iter().filter_map(|e| Stage::new(e.kind)).collect();
        process_rows(&stages, &mut single, w, 0, Affine::IDENTITY);
        assert_eq!(par, single);
    }
}
