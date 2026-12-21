//! Эффекты слоёв и папок: недеструктивная попиксельная обработка всего,
//! что лежит внутри. Хранятся в узле, применяются при рендере и запекаются
//! в PNG при экспорте.

use crate::Rgba;
use serde::{Deserialize, Serialize};

/// Эффект слоя или папки. Порядок в списке — порядок применения.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Effect {
    /// Выключенный эффект хранится, но не рисуется.
    #[serde(default = "enabled_default")]
    pub enabled: bool,
    pub kind: EffectKind,
}

const fn enabled_default() -> bool {
    true
}

/// Распределение шума.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum NoiseDistribution {
    #[default]
    Uniform,
    Gaussian,
}

impl NoiseDistribution {
    pub const ALL: [Self; 2] = [Self::Uniform, Self::Gaussian];

    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Uniform => "Равномерный",
            Self::Gaussian => "По Гауссу",
        }
    }
}

/// Параметры в единицах интерфейса (градусы и проценты), как в Photoshop.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub enum EffectKind {
    /// Цветовой тон −180…180°, насыщенность и светлота −100…100 %.
    HueSaturation { hue: f32, saturation: f32, lightness: f32 },
    /// Яркость и контраст −100…100 %.
    BrightnessContrast { brightness: f32, contrast: f32 },
    /// Шум 0…100 %: цветной или монохромный. Зерно привязано к пикселям документа,
    /// `seed` различает несколько шумов на одном слое.
    Noise { amount: f32, distribution: NoiseDistribution, monochromatic: bool, seed: u32 },
    /// Размытие по Гауссу: радиус 0…250 px документа (σ = радиус / 2).
    Blur { radius: f32 },
    /// Размытие того, что под слоем, в пределах силуэта слоя — как `backdrop-filter: blur()`.
    BackdropBlur { radius: f32 },
    /// Тень от содержимого слоя под ним: цвет, непрозрачность 0…100 %, направление
    /// в градусах (0 — вправо, 90 — вниз), сдвиг и размытие в px документа.
    Shadow { color: Rgba, opacity: f32, angle: f32, distance: f32, blur: f32 },
}

/// Тип эффекта без параметров: пункты меню и подписи.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum EffectType {
    HueSaturation,
    BrightnessContrast,
    Noise,
    Blur,
    BackdropBlur,
    Shadow,
}

impl EffectType {
    pub const ALL: [Self; 6] =
        [Self::HueSaturation, Self::BrightnessContrast, Self::Noise, Self::Blur, Self::BackdropBlur, Self::Shadow];

    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::HueSaturation => "Цвет",
            Self::BrightnessContrast => "Свет",
            Self::Noise => "Шум",
            Self::Blur => "Размытие",
            Self::BackdropBlur => "Размытие фона",
            Self::Shadow => "Тень",
        }
    }

    /// Эффект с нейтральными параметрами (шум — с заметной силой, иначе его не видно).
    #[must_use]
    pub const fn default_kind(self, seed: u32) -> EffectKind {
        match self {
            Self::HueSaturation => EffectKind::HueSaturation { hue: 0.0, saturation: 0.0, lightness: 0.0 },
            Self::BrightnessContrast => EffectKind::BrightnessContrast { brightness: 0.0, contrast: 0.0 },
            Self::Noise => {
                EffectKind::Noise { amount: 10.0, distribution: NoiseDistribution::Uniform, monochromatic: false, seed }
            }
            Self::Blur => EffectKind::Blur { radius: 4.0 },
            Self::BackdropBlur => EffectKind::BackdropBlur { radius: 10.0 },
            Self::Shadow => {
                EffectKind::Shadow { color: Rgba::BLACK, opacity: 50.0, angle: 90.0, distance: 6.0, blur: 6.0 }
            }
        }
    }
}

impl EffectKind {
    #[must_use]
    pub const fn effect_type(&self) -> EffectType {
        match self {
            Self::HueSaturation { .. } => EffectType::HueSaturation,
            Self::BrightnessContrast { .. } => EffectType::BrightnessContrast,
            Self::Noise { .. } => EffectType::Noise,
            Self::Blur { .. } => EffectType::Blur,
            Self::BackdropBlur { .. } => EffectType::BackdropBlur,
            Self::Shadow { .. } => EffectType::Shadow,
        }
    }

    /// Параметры ничего не меняют: такой эффект можно не считать.
    #[must_use]
    pub fn is_identity(&self) -> bool {
        match *self {
            Self::HueSaturation { hue, saturation, lightness } => hue == 0.0 && saturation == 0.0 && lightness == 0.0,
            Self::BrightnessContrast { brightness, contrast } => brightness == 0.0 && contrast == 0.0,
            Self::Noise { amount, .. } => amount <= 0.0,
            Self::Blur { radius } | Self::BackdropBlur { radius } => radius <= 0.0,
            Self::Shadow { opacity, .. } => opacity <= 0.0,
        }
    }

    /// Те же параметры, приведённые к допустимым диапазонам.
    #[must_use]
    pub const fn clamped(self) -> Self {
        match self {
            Self::HueSaturation { hue, saturation, lightness } => Self::HueSaturation {
                hue: hue.clamp(-180.0, 180.0),
                saturation: saturation.clamp(-100.0, 100.0),
                lightness: lightness.clamp(-100.0, 100.0),
            },
            Self::BrightnessContrast { brightness, contrast } => Self::BrightnessContrast {
                brightness: brightness.clamp(-100.0, 100.0),
                contrast: contrast.clamp(-100.0, 100.0),
            },
            Self::Noise { amount, distribution, monochromatic, seed } => {
                Self::Noise { amount: amount.clamp(0.0, 100.0), distribution, monochromatic, seed }
            }
            Self::Blur { radius } => Self::Blur { radius: radius.clamp(0.0, 250.0) },
            Self::BackdropBlur { radius } => Self::BackdropBlur { radius: radius.clamp(0.0, 250.0) },
            Self::Shadow { color, opacity, angle, distance, blur } => Self::Shadow {
                color,
                opacity: opacity.clamp(0.0, 100.0),
                angle,
                distance: distance.clamp(0.0, 1000.0),
                blur: blur.clamp(0.0, 250.0),
            },
        }
    }

    /// Насколько эффект выходит за рисунок, px документа: размытие и тень рисуют и за
    /// краем фигур — на столько расширяются границы экспорта и запекания.
    #[must_use]
    pub fn margin(&self) -> f64 {
        match self.clamped() {
            Self::Blur { radius } => f64::from(radius) * 1.5 + 1.0,
            // слой не шире себя, но фон под ним размывается с соседних пикселей
            Self::BackdropBlur { radius } => f64::from(radius) * 1.5 + 1.0,
            Self::Shadow { distance, blur, .. } => f64::from(distance) + f64::from(blur) * 1.5 + 1.0,
            _ => 0.0,
        }
    }
}

impl Effect {
    #[must_use]
    pub const fn new(kind: EffectKind) -> Self {
        Self { enabled: true, kind }
    }

    /// Эффект участвует в рендере.
    #[must_use]
    pub fn is_active(&self) -> bool {
        self.enabled && !self.kind.is_identity()
    }
}

/// Сколько выходят за рисунок все активные эффекты вместе, px документа.
#[must_use]
pub fn effects_margin(effects: &[Effect]) -> f64 {
    effects.iter().filter(|e| e.is_active()).map(|e| e.kind.margin()).sum()
}

/// Только включённые эффекты с ненулевыми параметрами.
#[must_use]
pub fn active_effects(effects: &[Effect]) -> Vec<Effect> {
    effects.iter().copied().filter(Effect::is_active).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_are_identity_except_visible_ones() {
        // шум, размытие и тень по умолчанию заметны, иначе после добавления ничего не видно
        for t in EffectType::ALL {
            let kind = t.default_kind(1);
            assert_eq!(kind.effect_type(), t);
            let visible =
                matches!(t, EffectType::Noise | EffectType::Blur | EffectType::BackdropBlur | EffectType::Shadow);
            assert_eq!(kind.is_identity(), !visible);
        }
    }

    #[test]
    fn disabled_effects_are_skipped() {
        let mut fx = Effect::new(EffectType::Noise.default_kind(0));
        assert_eq!(active_effects(&[fx]).len(), 1);
        fx.enabled = false;
        assert!(active_effects(&[fx]).is_empty());
    }

    #[test]
    fn clamps_out_of_range_values() {
        let k = EffectKind::HueSaturation { hue: 400.0, saturation: -300.0, lightness: 5.0 }.clamped();
        assert_eq!(k, EffectKind::HueSaturation { hue: 180.0, saturation: -100.0, lightness: 5.0 });
    }
}
