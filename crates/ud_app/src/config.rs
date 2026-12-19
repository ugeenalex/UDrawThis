//! Настройки программы: масштаб интерфейса, тема, язык.
//!
//! Свои настройки — `$XDG_CONFIG_HOME/udrawthis/settings.json`. Пока их нет,
//! берутся настройки UKeyAnimate (`~/.config/ukeyanimate/settings.json`, в том
//! числе из её Flatpak-песочницы), чтобы программы выглядели одинаково.

use crate::i18n::Language;
use crate::theme::Theme;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct AppConfig {
    pub ui_scale: f32,
    pub theme: Theme,
    pub language: Language,
    /// Линейки, направляющие и привязка.
    pub view: crate::guides::ViewSettings,
    /// Под Wayland открывать окно через XWayland, чтобы работало перо планшета
    /// (меняется после перезапуска).
    pub tablet_x11: bool,
    /// Сглаживание карандаша 0..=1: помнится между запусками.
    pub pencil_smoothing: f64,
    /// Размер холста последнего созданного файла — им открывается стартовый экран.
    pub new_size: [u32; 2],
    /// Плавающие панели: развёрнута ли и ширина.
    pub panels: Panels,
}

/// Состояние плавающей панели в настройках.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct PanelState {
    pub open: bool,
    pub size: f32,
}

impl PanelState {
    pub fn dock(self) -> uare_ui::float::Dock {
        uare_ui::float::Dock { open: self.open, size: self.size }
    }

    pub fn from_dock(d: uare_ui::float::Dock) -> Self {
        Self { open: d.open, size: d.size.round() }
    }
}

/// «Слои» слева, «Свойства» справа.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Panels {
    pub left: PanelState,
    pub right: PanelState,
}

impl Default for Panels {
    fn default() -> Self {
        Self { left: PanelState { open: true, size: 280.0 }, right: PanelState { open: true, size: 330.0 } }
    }
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            ui_scale: 1.0,
            theme: Theme::Dark,
            language: Language::from_system(),
            view: crate::guides::ViewSettings::default(),
            tablet_x11: true,
            pencil_smoothing: 0.5,
            new_size: [512, 512],
            panels: Panels::default(),
        }
    }
}

const UKEYANIMATE_DIR: &str = "ukeyanimate";
const OWN_DIR: &str = "udrawthis";
const FILE: &str = "settings.json";

fn home() -> Option<PathBuf> {
    std::env::var_os("HOME").map(PathBuf::from)
}

/// `$XDG_CONFIG_HOME` или `~/.config`. Во Flatpak это каталог песочницы.
fn config_home() -> Option<PathBuf> {
    std::env::var_os("XDG_CONFIG_HOME").map(PathBuf::from).or_else(|| home().map(|h| h.join(".config")))
}

/// Каталог своих настроек программы.
pub fn own_dir() -> Option<PathBuf> {
    config_home().map(|c| c.join(OWN_DIR))
}

/// Где может лежать файл UKeyAnimate: обычная установка и любая Flatpak-песочница.
fn ukeyanimate_candidates() -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = config_home().into_iter().map(|c| c.join(UKEYANIMATE_DIR).join(FILE)).collect();
    if let Some(home) = home() {
        out.push(home.join(".config").join(UKEYANIMATE_DIR).join(FILE));
        if let Ok(apps) = std::fs::read_dir(home.join(".var/app")) {
            out.extend(apps.flatten().map(|app| app.path().join("config").join(UKEYANIMATE_DIR).join(FILE)));
        }
    }
    out.dedup();
    out
}

fn read(path: &Path) -> Option<AppConfig> {
    let text = std::fs::read_to_string(path).ok()?;
    match serde_json::from_str(&text) {
        Ok(config) => Some(config),
        Err(err) => {
            log::warn!("не прочитать {}: {err}", path.display());
            None
        }
    }
}

impl AppConfig {
    /// Свои настройки, иначе настройки UKeyAnimate, иначе по умолчанию.
    #[must_use]
    pub fn load() -> Self {
        let own = own_dir().map(|d| d.join(FILE));
        own.as_deref()
            .and_then(read)
            .or_else(|| ukeyanimate_candidates().iter().find_map(|p| read(p)))
            .unwrap_or_default()
    }

    pub fn save(&self) -> std::io::Result<()> {
        let dir = own_dir().ok_or_else(|| std::io::Error::other("не задан HOME"))?;
        std::fs::create_dir_all(&dir)?;
        let json = serde_json::to_string_pretty(self).map_err(std::io::Error::other)?;
        std::fs::write(dir.join(FILE), json)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_ukeyanimate_file_and_fills_missing_fields() {
        let c: AppConfig = serde_json::from_str(r#"{ "ui_scale": 1.25, "theme": "Light", "language": "En" }"#).unwrap();
        assert_eq!(
            c,
            AppConfig { ui_scale: 1.25, theme: Theme::Light, language: Language::En, ..AppConfig::default() }
        );
        let partial: AppConfig = serde_json::from_str(r#"{ "theme": "Light" }"#).unwrap();
        assert!((partial.ui_scale - 1.0).abs() < f32::EPSILON);
    }
}
