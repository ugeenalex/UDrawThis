//! Стартовый экран из общего крейта `uare-ui` (как в UKeyAnimate): размер нового файла
//! с пресетами и недавние файлы. Здесь — свои пресеты UDrawThis и реакция на выбор.

use crate::app::UDrawApp;
use crate::doc_state::DocState;
use eframe::egui;
use uare_ui::start::{Group, Preset, StartAction, StartView};
use ud_model::Canvas;

/// Свои пресеты UDrawThis — перед общими: квадратные холсты под иконки, спрайты и арт.
const GROUPS: &[Group] = &[Group {
    ru: "Квадрат",
    en: "Square",
    presets: &[
        Preset { ru: "Иконка", en: "Icon", width: 256, height: 256 },
        Preset { ru: "Спрайт", en: "Sprite", width: 512, height: 512 },
        Preset { ru: "Средний", en: "Medium", width: 1024, height: 1024 },
        Preset { ru: "Крупный", en: "Large", width: 2048, height: 2048 },
    ],
}];

pub fn show(app: &mut UDrawApp, ui: &mut egui::Ui) {
    let icon = app.about.logo_source(ui.ctx(), 48.0);
    let Some(start) = app.start.as_mut() else { return };
    let view =
        StartView { app_name: "UDrawThis", icon, groups: GROUPS, recent: app.recent.paths(), can_close: !app.blank };
    let Some(action) = start.show(ui, &view) else { return };
    match action {
        StartAction::Create { width, height } => {
            let canvas = Canvas { width, height, ..Canvas::default() };
            app.add_doc(DocState::new_sized(canvas));
            app.canvas.fit_requested = true;
            app.update_config(&ui.ctx().clone(), |c| c.new_size = [width, height]);
            app.after_change();
            app.info(format!("Новый файл {width} × {height}"));
        }
        StartAction::Open(path) => app.open_files(vec![path]),
        StartAction::Browse => app.open_dialog(),
        StartAction::ClearRecent => app.clear_recent(),
        StartAction::Close => app.start = None,
    }
}
