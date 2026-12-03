//! Эффекты слоёв и папок: недеструктивная попиксельная обработка всего,
//! что лежит внутри. Хранятся в узле, применяются при рендере и запекаются
//! в PNG при экспорте.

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
}

/// Тип эффекта без параметров: пункты меню и подписи.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum EffectType {
    HueSaturation,
    BrightnessContrast,
    Noise,
}

impl EffectType {
    pub const ALL: [Self; 3] = [Self::HueSaturation, Self::BrightnessContrast, Self::Noise];

    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::HueSaturation => "Цветовой тон / Насыщенность",
            Self::BrightnessContrast => "Яркость / Контраст",
            Self::Noise => "Шум",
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
        }
    }

    /// Параметры ничего не меняют: такой эффект можно не считать.
    #[must_use]
    pub fn is_identity(&self) -> bool {
        match *self {
            Self::HueSaturation { hue, saturation, lightness } => hue == 0.0 && saturation == 0.0 && lightness == 0.0,
            Self::BrightnessContrast { brightness, contrast } => brightness == 0.0 && contrast == 0.0,
            Self::Noise { amount, .. } => amount <= 0.0,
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

/// Только включённые эффекты с ненулевыми параметрами.
#[must_use]
pub fn active_effects(effects: &[Effect]) -> Vec<Effect> {
    effects.iter().copied().filter(Effect::is_active).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_are_identity_except_noise() {
        for t in EffectType::ALL {
            let kind = t.default_kind(1);
            assert_eq!(kind.effect_type(), t);
            assert_eq!(kind.is_identity(), t != EffectType::Noise);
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
