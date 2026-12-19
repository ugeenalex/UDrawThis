//! Что показывает «О программе»; `version.json` публикует CI рядом с Flatpak-репозиторием.

use uare_ui::about::AppInfo;

pub const INFO: AppInfo = AppInfo {
    name: "UDrawThis",
    version: env!("CARGO_PKG_VERSION"),
    version_url: "https://ugeenalex.github.io/UDrawThis/version.json",
};
