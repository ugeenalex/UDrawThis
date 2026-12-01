use serde::{Deserialize, Serialize};

/// Цвет RGBA с непремультиплицированной альфой, компоненты 0..=1.
///
/// Допущение v0.1: каналы хранятся в sRGB (как их показывает палитра), а не в
/// линейном пространстве из документа архитектуры. Это совпадает с конвейером
/// tiny-skia и egui; переход на линейное смешивание — вместе с vello.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Rgba {
    pub r: f32,
    pub g: f32,
    pub b: f32,
    pub a: f32,
}

impl Rgba {
    pub const BLACK: Self = Self::new(0.0, 0.0, 0.0, 1.0);
    pub const WHITE: Self = Self::new(1.0, 1.0, 1.0, 1.0);
    pub const TRANSPARENT: Self = Self::new(0.0, 0.0, 0.0, 0.0);

    #[must_use]
    pub const fn new(r: f32, g: f32, b: f32, a: f32) -> Self {
        Self { r, g, b, a }
    }

    #[must_use]
    pub fn from_rgba8([r, g, b, a]: [u8; 4]) -> Self {
        let f = |v: u8| f32::from(v) / 255.0;
        Self::new(f(r), f(g), f(b), f(a))
    }

    #[must_use]
    pub fn to_rgba8(self) -> [u8; 4] {
        // Значение уже зажато в 0..=255, поэтому приведение без потерь смысла.
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let q = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u8;
        [q(self.r), q(self.g), q(self.b), q(self.a)]
    }

    /// Тот же цвет с альфой, умноженной на `factor`.
    #[must_use]
    pub fn with_alpha_factor(self, factor: f32) -> Self {
        Self { a: (self.a * factor).clamp(0.0, 1.0), ..self }
    }

    /// Линейная смесь: `t = 0` — `self`, `t = 1` — `other`.
    #[must_use]
    pub fn lerp(self, other: Self, t: f32) -> Self {
        let mix = |a: f32, b: f32| a + (b - a) * t.clamp(0.0, 1.0);
        Self::new(mix(self.r, other.r), mix(self.g, other.g), mix(self.b, other.b), mix(self.a, other.a))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rgba8_roundtrip() {
        let c = [12, 200, 255, 0];
        assert_eq!(Rgba::from_rgba8(c).to_rgba8(), c);
    }
}
