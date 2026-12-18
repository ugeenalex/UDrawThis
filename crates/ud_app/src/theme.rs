//! Тема — из общего крейта `uare-ui` (одинаковая в UDrawThis и UKeyAnimate). Здесь — обёртка
//! с прежним API программы: тема в настройках, палитра по контексту, размеры по гайду.

use eframe::egui::{self, Color32};
use serde::{Deserialize, Serialize};

pub use uare_ui::theme::{DARK, GUIDE, LIGHT, Palette};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Theme {
    #[default]
    Dark,
    Light,
}

const fn hex(rgb: u32) -> Color32 {
    // Компоненты извлекаются масками, усечение до u8 — намеренное.
    #[allow(clippy::cast_possible_truncation)]
    Color32::from_rgb((rgb >> 16) as u8, (rgb >> 8) as u8, rgb as u8)
}

/// Цвета слоёв по кругу (§2, смысловые цвета).
pub const LAYER_COLORS: [Color32; 8] = [
    hex(0x4DD0E1),
    hex(0xBA68C8),
    hex(0xFFD54F),
    hex(0x66BB6A),
    hex(0xFF7043),
    hex(0x42A5F5),
    hex(0xFF8A65),
    hex(0xF06292),
];

/// Размеры из §3–4 гайда.
pub const TITLE_SIZE: f32 = uare_ui::theme::TITLE_SIZE;
pub const TEXT_SIZE: f32 = uare_ui::theme::BODY_SIZE;
pub const ROW_HEIGHT: f32 = uare_ui::theme::ROW_H;
pub const FIELD_HEIGHT: f32 = 28.0;
pub const LABEL_WIDTH: f32 = uare_ui::theme::LABEL_W;
pub const LIST_ROW_HEIGHT: f32 = uare_ui::theme::LAYER_H;
pub const HEADER_HEIGHT: f32 = 32.0;
pub const ICON_SIZE: f32 = 16.0;
pub const ICON_BUTTON: f32 = 24.0;

impl Theme {
    #[must_use]
    pub const fn palette(self) -> &'static Palette {
        match self {
            Self::Dark => &DARK,
            Self::Light => &LIGHT,
        }
    }

    /// Прозрачность выключенной иконки в строке списка.
    #[must_use]
    pub const fn off_alpha(self) -> f32 {
        match self {
            Self::Dark => 0.6,
            Self::Light => 0.45,
        }
    }
}

/// Текущая палитра из контекста.
#[must_use]
pub fn palette(ctx: &egui::Context) -> &'static Palette {
    current(ctx).palette()
}

#[must_use]
pub fn current(ctx: &egui::Context) -> Theme {
    match ctx.theme() {
        egui::Theme::Dark => Theme::Dark,
        egui::Theme::Light => Theme::Light,
    }
}

/// Применяет тему и масштаб интерфейса ко всему окну.
pub fn apply(ctx: &egui::Context, theme: Theme, ui_scale: f32) {
    uare_ui::theme::apply(ctx, theme == Theme::Light);
    ctx.set_zoom_factor(ui_scale.clamp(0.8, 1.75));
}
