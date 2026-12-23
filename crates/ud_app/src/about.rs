//! «О программе» — окно и проверка обновлений из общего крейта `uare-ui` (как в UKeyAnimate).
//! Здесь только логотип: PNG декодируется в текстуру сам, без загрузчиков картинок egui.

use crate::about_info::INFO;
use crate::i18n::tr;
use eframe::egui::{self, TextureHandle, TextureOptions, Vec2};
use uare_ui::about::About;

pub struct AboutWindow {
    inner: About,
    logo: Option<TextureHandle>,
}

impl std::fmt::Debug for AboutWindow {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AboutWindow").field("open", &self.inner.open).finish_non_exhaustive()
    }
}

impl AboutWindow {
    /// Запускает фоновую проверку обновлений.
    pub fn new(ctx: &egui::Context) -> Self {
        Self { inner: About::new(ctx, INFO), logo: None }
    }

    pub fn show_window(&mut self, _ctx: &egui::Context) {
        self.inner.open = true;
    }

    /// Новая версия, о которой ещё не сообщали в строке состояния.
    pub fn take_announcement(&mut self) -> Option<String> {
        self.inner.take_announcement()
    }

    fn logo(&mut self, ctx: &egui::Context) -> &TextureHandle {
        self.logo.get_or_insert_with(|| {
            let icon =
                eframe::icon_data::from_png_bytes(include_bytes!("../../../data/icons/256.png")).unwrap_or_default();
            let size = [icon.width as usize, icon.height as usize];
            let image = if icon.rgba.len() == size[0] * size[1] * 4 {
                egui::ColorImage::from_rgba_unmultiplied(size, &icon.rgba)
            } else {
                egui::ColorImage::new([1, 1], vec![egui::Color32::TRANSPARENT])
            };
            ctx.load_texture("about-logo", image, TextureOptions::LINEAR)
        })
    }

    /// Логотип программы как картинка egui заданного размера (стартовый экран).
    pub fn logo_source(&mut self, ctx: &egui::Context, size: f32) -> egui::ImageSource<'static> {
        let logo = self.logo(ctx).id();
        egui::ImageSource::Texture(egui::load::SizedTexture::new(logo, Vec2::splat(size)))
    }

    /// `renderer` — чем рисуется холст: видно здесь, а не в строке состояния.
    pub fn ui(&mut self, ctx: &egui::Context, renderer: &str) {
        if !self.inner.open {
            return;
        }
        let logo = self.logo(ctx).id();
        self.inner.window(
            ctx,
            egui::ImageSource::Texture(egui::load::SizedTexture::new(logo, Vec2::splat(96.0))),
            Some(tr(renderer)),
        );
    }
}
