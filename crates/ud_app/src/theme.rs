//! Тема по гайду UKeyAnimate (`docs/UI_GUIDELINES.md`): палитры, шрифты, размеры.
//! Все цвета интерфейса берутся только отсюда.

use eframe::egui::{self, Color32, CornerRadius, FontFamily, FontId, Margin, Stroke, TextStyle, Vec2};
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Theme {
    #[default]
    Dark,
    Light,
}

/// Роли цветов из §2 гайда, которые использует UDrawThis.
#[derive(Clone, Copy, Debug)]
pub struct Palette {
    pub bg: Color32,
    pub panel: Color32,
    pub header: Color32,
    pub field: Color32,
    pub button: Color32,
    pub button_hover: Color32,
    pub button_stroke: Color32,
    pub text: Color32,
    pub text_weak: Color32,
    pub selection: Color32,
    pub accent: Color32,
    pub separator: Color32,
    pub faint: Color32,
    pub row: Color32,
    pub row_hover: Color32,
    pub viewport: Color32,
    pub canvas_stroke: Color32,
    pub handle_fill: Color32,
    pub gizmo: Color32,
    pub ruler_bg: Color32,
    pub ruler_fg: Color32,
}

const fn hex(rgb: u32) -> Color32 {
    // Компоненты извлекаются масками, усечение до u8 — намеренное.
    #[allow(clippy::cast_possible_truncation)]
    Color32::from_rgb((rgb >> 16) as u8, (rgb >> 8) as u8, rgb as u8)
}

pub const DARK: Palette = Palette {
    bg: hex(0x1E1F22),
    panel: hex(0x242528),
    header: hex(0x2C2D31),
    field: hex(0x141517),
    button: hex(0x34353A),
    button_hover: hex(0x404248),
    button_stroke: hex(0x50525A),
    text: hex(0xE2E3E6),
    text_weak: hex(0x96989E),
    selection: hex(0x243868),
    accent: hex(0x4A7DFF),
    separator: hex(0x38393E),
    faint: hex(0x28292D),
    row: hex(0x212225),
    row_hover: hex(0x2A2B30),
    viewport: hex(0x1E1E1E),
    canvas_stroke: hex(0x6E6E6E),
    handle_fill: hex(0x191919),
    gizmo: hex(0xFFC83C),
    ruler_bg: hex(0x181818),
    ruler_fg: hex(0x8C8C8C),
};

pub const LIGHT: Palette = Palette {
    bg: hex(0xD6D8DC),
    panel: hex(0xECEDF0),
    header: hex(0xE0E2E6),
    field: hex(0xFFFFFF),
    button: hex(0xD4D7DD),
    button_hover: hex(0xCED1D8),
    button_stroke: hex(0xA0A4AC),
    text: hex(0x1E1F22),
    text_weak: hex(0x64676E),
    selection: hex(0xC8D8FF),
    accent: hex(0x2864EB),
    separator: hex(0xCCCED4),
    faint: hex(0xE4E6EA),
    row: hex(0xF4F5F7),
    row_hover: hex(0xE2E5EB),
    viewport: hex(0xC4C4C4),
    canvas_stroke: hex(0x787878),
    handle_fill: hex(0xFAFAFA),
    gizmo: hex(0xEB8C00),
    ruler_bg: hex(0xE2E2E2),
    ruler_fg: hex(0x5F5F5F),
};

/// Направляющие и маркеры градиента (смысловой цвет гайда, одинаков в обеих темах).
pub const GUIDE: Color32 = hex(0x00C8E6);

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
pub const TITLE_SIZE: f32 = 15.0;
pub const TEXT_SIZE: f32 = 13.5;
pub const ROW_HEIGHT: f32 = 30.0;
pub const FIELD_HEIGHT: f32 = 28.0;
pub const LABEL_WIDTH: f32 = 104.0;
pub const LIST_ROW_HEIGHT: f32 = 34.0;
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

/// Текущая палитра из контекста (тема хранится в `Visuals::dark_mode`).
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
    let egui_theme = match theme {
        Theme::Dark => egui::Theme::Dark,
        Theme::Light => egui::Theme::Light,
    };
    ctx.set_theme(egui_theme);
    ctx.set_style_of(egui_theme, style(theme));
    ctx.set_zoom_factor(ui_scale.clamp(0.8, 1.75));
}

fn style(theme: Theme) -> egui::Style {
    let p = theme.palette();
    let mut style = match theme {
        Theme::Dark => egui::Style { visuals: egui::Visuals::dark(), ..egui::Style::default() },
        Theme::Light => egui::Style { visuals: egui::Visuals::light(), ..egui::Style::default() },
    };
    style.text_styles = [
        (TextStyle::Heading, FontId::new(TITLE_SIZE, FontFamily::Proportional)),
        (TextStyle::Body, FontId::new(TEXT_SIZE, FontFamily::Proportional)),
        (TextStyle::Button, FontId::new(TEXT_SIZE, FontFamily::Proportional)),
        (TextStyle::Small, FontId::new(TEXT_SIZE, FontFamily::Proportional)),
        (TextStyle::Monospace, FontId::new(TEXT_SIZE, FontFamily::Monospace)),
    ]
    .into();
    style.drag_value_text_style = TextStyle::Monospace;

    let s = &mut style.spacing;
    s.item_spacing = Vec2::splat(6.0);
    s.button_padding = Vec2::new(10.0, 4.0);
    s.interact_size = Vec2::new(28.0, 26.0);
    s.indent = 16.0;
    s.window_margin = Margin::same(10);
    s.menu_margin = Margin::same(6);
    s.scroll.floating = false;

    let v = &mut style.visuals;
    v.override_text_color = Some(p.text);
    v.weak_text_color = Some(p.text_weak);
    v.panel_fill = p.panel;
    v.window_fill = p.panel;
    v.window_stroke = Stroke::new(1.0, p.separator);
    v.window_corner_radius = CornerRadius::same(6);
    v.menu_corner_radius = CornerRadius::same(6);
    v.extreme_bg_color = p.field;
    v.text_edit_bg_color = Some(p.field);
    v.faint_bg_color = p.faint;
    v.code_bg_color = p.field;
    v.hyperlink_color = p.accent;
    v.selection.bg_fill = p.selection;
    v.selection.stroke = Stroke::new(1.0, p.accent);
    v.slider_trailing_fill = true;

    let radius = CornerRadius::same(4);
    let w = &mut v.widgets;
    w.noninteractive.bg_fill = p.panel;
    w.noninteractive.weak_bg_fill = p.panel;
    w.noninteractive.bg_stroke = Stroke::new(1.0, p.separator);
    w.noninteractive.fg_stroke = Stroke::new(1.0, p.text);
    w.noninteractive.corner_radius = radius;
    for (visuals, fill, stroke) in [
        (&mut w.inactive, p.button, Stroke::NONE),
        (&mut w.hovered, p.button_hover, Stroke::new(1.0, p.button_stroke)),
        (&mut w.active, p.button_hover, Stroke::new(1.0, p.accent)),
        (&mut w.open, p.button_hover, Stroke::new(1.0, p.button_stroke)),
    ] {
        visuals.bg_fill = fill;
        visuals.weak_bg_fill = fill;
        visuals.bg_stroke = stroke;
        visuals.fg_stroke = Stroke::new(1.0, p.text);
        visuals.corner_radius = radius;
        visuals.expansion = 0.0;
    }
    style
}
