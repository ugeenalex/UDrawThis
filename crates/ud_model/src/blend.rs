use serde::{Deserialize, Serialize};

/// Режим наложения слоя (набор как в `peniko::BlendMode` / tiny-skia).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum BlendMode {
    #[default]
    Normal,
    Multiply,
    Screen,
    Overlay,
    Darken,
    Lighten,
    ColorDodge,
    ColorBurn,
    HardLight,
    SoftLight,
    Difference,
    Exclusion,
    Hue,
    Saturation,
    Color,
    Luminosity,
}

impl BlendMode {
    pub const ALL: [Self; 16] = [
        Self::Normal,
        Self::Multiply,
        Self::Screen,
        Self::Overlay,
        Self::Darken,
        Self::Lighten,
        Self::ColorDodge,
        Self::ColorBurn,
        Self::HardLight,
        Self::SoftLight,
        Self::Difference,
        Self::Exclusion,
        Self::Hue,
        Self::Saturation,
        Self::Color,
        Self::Luminosity,
    ];

    /// Подпись для интерфейса.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Normal => "Обычный",
            Self::Multiply => "Умножение",
            Self::Screen => "Экран",
            Self::Overlay => "Перекрытие",
            Self::Darken => "Затемнение",
            Self::Lighten => "Замена светлым",
            Self::ColorDodge => "Осветление основы",
            Self::ColorBurn => "Затемнение основы",
            Self::HardLight => "Жёсткий свет",
            Self::SoftLight => "Мягкий свет",
            Self::Difference => "Разница",
            Self::Exclusion => "Исключение",
            Self::Hue => "Цветовой тон",
            Self::Saturation => "Насыщенность",
            Self::Color => "Цветность",
            Self::Luminosity => "Яркость",
        }
    }
}
