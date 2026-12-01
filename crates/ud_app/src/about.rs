//! Окно «О программе» как в UKeyAnimate: логотип, название, версия, проверка
//! обновлений и подпись автора. Проверка идёт в фоновом потоке и не блокирует
//! интерфейс: она читает `version.json` с сайта flatpak-репозитория.

use crate::i18n::{tf, tr};
use crate::theme;
use eframe::egui::{self, RichText, TextureHandle, TextureOptions, Vec2};
use std::sync::mpsc::{self, Receiver};

/// Версия этой сборки.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");
/// Файл с последней опубликованной версией (пишет `flatpak/publish-repo.sh`).
const VERSION_URL: &str = "https://ugeenalex.github.io/UDrawThis/version.json";
const AUTHOR: &str = "Created by UAreCreative";

/// Состояние проверки обновлений.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Update {
    Checking,
    UpToDate,
    Available(String),
    Failed(String),
}

#[derive(Default)]
pub struct AboutWindow {
    pub open: bool,
    logo: Option<TextureHandle>,
    update: Option<Update>,
    pending: Option<Receiver<Update>>,
}

impl std::fmt::Debug for AboutWindow {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AboutWindow").field("open", &self.open).field("update", &self.update).finish_non_exhaustive()
    }
}

/// Номер версии `a.b.c` для сравнения; лишние части и суффиксы отбрасываются.
fn parse_version(text: &str) -> Option<[u32; 3]> {
    let mut parts = text.trim().trim_start_matches('v').split(['.', '-', '+']);
    let mut next = || parts.next().and_then(|p| p.parse().ok());
    Some([next()?, next().unwrap_or(0), next().unwrap_or(0)])
}

/// Сравнивает опубликованную версию с текущей.
fn compare(latest: &str) -> Update {
    match (parse_version(latest), parse_version(VERSION)) {
        (Some(remote), Some(local)) if remote > local => Update::Available(latest.trim().to_owned()),
        (Some(_), Some(_)) => Update::UpToDate,
        _ => Update::Failed(tf("непонятная версия «{}»", &[&latest])),
    }
}

/// Версия из `version.json`: `{ "version": "0.5.0" }`.
fn parse_manifest(json: &str) -> Result<String, String> {
    let value: serde_json::Value = serde_json::from_str(json).map_err(|e| e.to_string())?;
    value.get("version").and_then(|v| v.as_str()).map(str::to_owned).ok_or_else(|| "нет поля version".to_owned())
}

fn fetch_latest() -> Result<String, String> {
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .timeout_global(Some(std::time::Duration::from_secs(10)))
        .user_agent(concat!("UDrawThis/", env!("CARGO_PKG_VERSION")))
        .build()
        .into();
    let mut response = agent.get(VERSION_URL).call().map_err(|e| e.to_string())?;
    let body = response.body_mut().read_to_string().map_err(|e| e.to_string())?;
    parse_manifest(&body)
}

impl AboutWindow {
    /// Открывает окно и запускает проверку обновлений, если она ещё не шла.
    pub fn show_window(&mut self, ctx: &egui::Context) {
        self.open = true;
        if self.pending.is_none() && !matches!(self.update, Some(Update::UpToDate | Update::Available(_))) {
            let (tx, rx) = mpsc::channel();
            let repaint = ctx.clone();
            std::thread::spawn(move || {
                let result = fetch_latest().map_or_else(Update::Failed, |v| compare(&v));
                // Окно могли закрыть — получатель тогда уже не ждёт, это не ошибка.
                let _ = tx.send(result);
                repaint.request_repaint();
            });
            self.pending = Some(rx);
            self.update = Some(Update::Checking);
        }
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

    pub fn ui(&mut self, ctx: &egui::Context) {
        if let Some(rx) = &self.pending
            && let Ok(result) = rx.try_recv()
        {
            self.update = Some(result);
            self.pending = None;
        }
        if !self.open {
            return;
        }
        let p = theme::palette(ctx);
        let logo = self.logo(ctx).clone();
        let update = self.update.clone();
        let mut open = self.open;
        egui::Window::new(tr("О программе"))
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .pivot(egui::Align2::CENTER_CENTER)
            .default_pos(ctx.content_rect().center())
            .min_width(300.0)
            .show(ctx, |ui| {
                ui.vertical_centered(|ui| {
                    ui.add_space(8.0);
                    ui.add(egui::Image::new((logo.id(), Vec2::splat(128.0))).corner_radius(16));
                    ui.add_space(8.0);
                    ui.label(RichText::new("UDrawThis").size(theme::TITLE_SIZE).color(p.text));
                    ui.label(RichText::new(tf("Версия {}", &[&VERSION])).color(p.text_weak));
                    ui.add_space(4.0);
                    match update {
                        Some(Update::Checking) => {
                            ui.horizontal(|ui| {
                                ui.spinner();
                                ui.label(RichText::new(tr("Проверка обновлений…")).color(p.text_weak));
                            });
                        }
                        Some(Update::UpToDate) => {
                            ui.label(RichText::new(tr("Установлена последняя версия")).color(p.text_weak));
                        }
                        Some(Update::Available(version)) => {
                            ui.label(RichText::new(tf("Доступна версия {}", &[&version])).color(p.accent));
                            ui.label(RichText::new(tr("Обновить: flatpak update")).monospace().color(p.text_weak));
                        }
                        Some(Update::Failed(err)) => {
                            ui.label(RichText::new(tr("Не удалось проверить обновления")).color(p.text_weak))
                                .on_hover_text(err);
                        }
                        None => {}
                    }
                    ui.add_space(8.0);
                    ui.separator();
                    ui.label(RichText::new(AUTHOR).color(p.text_weak));
                });
            });
        self.open = open;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions_compare_numerically() {
        assert_eq!(parse_version("0.10.2"), Some([0, 10, 2]));
        assert_eq!(parse_version("v1.2"), Some([1, 2, 0]));
        assert!(parse_version("x").is_none());
        assert_eq!(compare("999.0.0"), Update::Available("999.0.0".to_owned()));
        assert_eq!(compare(VERSION), Update::UpToDate);
        assert_eq!(compare("0.0.1"), Update::UpToDate);
    }

    #[test]
    fn reads_published_manifest() {
        assert_eq!(parse_manifest(r#"{ "version": "0.5.0" }"#).as_deref(), Ok("0.5.0"));
        assert!(parse_manifest("{}").is_err());
    }
}
