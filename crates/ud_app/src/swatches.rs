//! Образцы цвета: палитра программы в `$XDG_CONFIG_HOME/udrawthis/swatches.json`,
//! общая для всех документов.

use crate::config;
use serde::{Deserialize, Serialize};

const FILE: &str = "swatches.json";

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Swatches {
    /// Цвета sRGB с альфой.
    pub colors: Vec<[u8; 4]>,
}

/// Палитра по умолчанию: серые, основные цвета, тона кожи.
const DEFAULT: [u32; 24] = [
    0x00_0000, 0x40_4040, 0x80_8080, 0xBF_BFBF, 0xFF_FFFF, 0xE5_3935, 0xFB_8C00, 0xFD_D835, 0x7C_B342, 0x43_A047,
    0x00_ACC1, 0x1E_88E5, 0x39_49AB, 0x5E_35B1, 0x8E_24AA, 0xD8_1B60, 0x6D_4C41, 0xA1_887F, 0xFF_E0BD, 0xF8_D9C0,
    0xE0_AC69, 0xC6_8642, 0x8D_5524, 0x3E_2723,
];

impl Default for Swatches {
    fn default() -> Self {
        let colors = DEFAULT
            .iter()
            .map(|&rgb| {
                let [_, r, g, b] = rgb.to_be_bytes();
                [r, g, b, 255]
            })
            .collect();
        Self { colors }
    }
}

impl Swatches {
    #[must_use]
    pub fn load() -> Self {
        let Some(path) = config::own_dir().map(|d| d.join(FILE)) else { return Self::default() };
        let Ok(text) = std::fs::read_to_string(&path) else { return Self::default() };
        serde_json::from_str(&text).unwrap_or_else(|err| {
            log::warn!("не прочитать {}: {err}", path.display());
            Self::default()
        })
    }

    pub fn save(&self) -> std::io::Result<()> {
        let dir = config::own_dir().ok_or_else(|| std::io::Error::other("не задан HOME"))?;
        std::fs::create_dir_all(&dir)?;
        let json = serde_json::to_string_pretty(self).map_err(std::io::Error::other)?;
        std::fs::write(dir.join(FILE), json)
    }

    /// Добавляет цвет, если такого ещё нет. `true` — палитра изменилась.
    pub fn add(&mut self, color: [u8; 4]) -> bool {
        if self.colors.contains(&color) {
            return false;
        }
        self.colors.push(color);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_palette_is_opaque_and_unique() {
        let s = Swatches::default();
        assert!(s.colors.iter().all(|c| c[3] == 255));
        let mut sorted = s.colors.clone();
        sorted.sort_unstable();
        sorted.dedup();
        assert_eq!(sorted.len(), s.colors.len());
        assert_eq!(s.colors[0], [0, 0, 0, 255]);
    }
}
