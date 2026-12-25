//! Эффекты слоёв и папок в интерфейсе: карточка «Эффекты» в «Свойствах» и пункты
//! контекстного меню строки «Слоёв».
//!
//! В карточке — все виды эффектов с тумблерами: включённый показывает свои настройки,
//! выключенный хранит их до следующего включения. Эффекты есть только у слоёв и папок
//! и действуют на всё, что в них вложено. Любая правка — команда [`SetEffects`] со всем
//! новым списком: отмена возвращает список целиком.

use crate::app::UDrawApp;
use crate::i18n::{tr, tr_ctx};
use crate::widgets;
use eframe::egui;
use ud_model::command::{SetEffects, SetMask};
use ud_model::{Command, Document, Effect, EffectKind, EffectType, NodeId, NoiseDistribution};

/// Что пользователь сделал с эффектами в меню строки «Слоёв».
#[derive(Clone, Copy, Debug)]
pub enum EffectAction {
    RemoveAll(NodeId),
}

/// Команда для действия; `None` — узел не слой.
#[must_use]
pub fn command(doc: &Document, action: EffectAction) -> Option<Box<dyn Command>> {
    let effects = |id: NodeId| doc.node(id).filter(|n| n.is_layer()).map(|n| n.effects().to_vec());
    let EffectAction::RemoveAll(id) = action;
    effects(id)?;
    Some(Box::new(SetEffects::new("удаление эффектов", id, Vec::new())))
}

/// Список эффектов, где эффект вида `kind` включён или выключен: включение добавляет его
/// с настройками по умолчанию, если его ещё не было; выключение сохраняет настройки.
#[must_use]
pub fn switched(id: NodeId, effects: &[Effect], kind: EffectType, on: bool) -> Vec<Effect> {
    let mut list = effects.to_vec();
    match list.iter_mut().find(|e| e.kind.effect_type() == kind) {
        Some(e) => e.enabled = on,
        None if on => list.push(Effect::new(kind.default_kind(noise_seed(id, list.len())))),
        None => {}
    }
    list
}

/// Зерно шума: разное у слоёв и у нескольких шумов одного слоя, но стабильное.
#[allow(clippy::cast_possible_truncation)]
fn noise_seed(id: NodeId, index: usize) -> u32 {
    (id.raw() as u32).wrapping_mul(0x9E37_79B9) ^ (index as u32).wrapping_mul(0x85EB_CA6B)
}

/// Пункты эффектов в контекстном меню строки слоя или папки.
pub fn layer_menu(ui: &mut egui::Ui, doc: &Document, id: NodeId, actions: &mut Vec<EffectAction>) {
    let Some(node) = doc.node(id).filter(|n| n.is_layer()) else { return };
    if node.effects().is_empty() {
        return;
    }
    ui.separator();
    if crate::edit::item(ui, true, "Удалить все эффекты", "") {
        actions.push(EffectAction::RemoveAll(id));
    }
}

/// Цвет тени слоя для окна «Цвет»; `None` — у слоя нет тени.
pub fn shadow_color(app: &UDrawApp, layer: NodeId) -> Option<[f32; 4]> {
    app.doc.doc.node(layer)?.effects().iter().find_map(|e| match e.kind {
        EffectKind::Shadow { color, .. } => Some([color.r, color.g, color.b, color.a]),
        _ => None,
    })
}

/// Новый цвет тени из окна «Цвет» — шаг истории на весь жест.
pub fn set_shadow_color(app: &mut UDrawApp, layer: NodeId, [r, g, b, a]: [f32; 4]) {
    let Some(mut effects) = app.doc.doc.node(layer).map(|n| n.effects().to_vec()) else { return };
    let Some(EffectKind::Shadow { color, .. }) =
        effects.iter_mut().map(|e| &mut e.kind).find(|k| matches!(k, EffectKind::Shadow { .. }))
    else {
        return;
    };
    *color = ud_model::Rgba::new(r, g, b, a);
    app.execute_ui_edit(vec![Box::new(SetEffects::new("эффект", layer, effects))]);
}

/// Слой, чьи эффекты показываются в «Свойствах»: единственный выбранный в «Слоях».
fn shown_layer(app: &UDrawApp) -> Option<NodeId> {
    match app.layers_panel.selected.as_slice() {
        [id] => Some(*id).filter(|&id| app.doc.doc.node(id).is_some_and(ud_model::Node::is_layer)),
        _ => None,
    }
}

/// Карточка «Слой»: тумблер «Маска» у единственного выбранного слоя с фигурами.
pub fn mask_section(app: &mut UDrawApp, ui: &mut egui::Ui) {
    let Some(layer) = shown_layer(app) else { return };
    let Some(node) = app.doc.doc.node(layer).filter(|n| n.can_mask()) else { return };
    let was = node.is_mask();
    let mut on = was;
    widgets::section_when(
        ui,
        "layer",
        tr("Слой"),
        (layer, was),
        |ui| {
            uare_ui::controls::help(
                ui,
                tr(
                    "Маска не рисуется, а обрезает по своей форме слои, вложенные в неё: перетащите их на маску в «Слоях». Полупрозрачное в маске видно частично",
                ),
            );
        },
        |ui| {
            uare_ui::controls::switch_row(ui, tr("Маска"), &mut on);
        },
    );
    if on != was {
        app.execute(Box::new(SetMask::new(layer, on)));
    }
}

/// Карточка «Эффекты» выбранного слоя: все виды с тумблерами, под включённым — его
/// настройки. Пока тянут ползунок — один шаг истории.
pub fn section(app: &mut UDrawApp, ui: &mut egui::Ui) {
    let Some(layer) = shown_layer(app) else { return };
    let Some(effects) = app.doc.doc.node(layer).map(|n| n.effects().to_vec()) else { return };
    let mut edited = effects.clone();
    let mut pick_shadow = false;
    let applied = effects.iter().any(|e| e.enabled);
    widgets::section_when(
        ui,
        "effects",
        tr("Эффекты"),
        (layer, applied),
        |ui| {
            uare_ui::controls::help(
                ui,
                tr("Действуют на слой и всё, что в нём. Выключенный эффект хранит свои настройки"),
            );
        },
        |ui| {
            for kind in EffectType::ALL {
                let mut on = edited.iter().any(|e| e.kind.effect_type() == kind && e.enabled);
                if uare_ui::controls::switch_row(ui, tr(kind.label()), &mut on).changed() {
                    edited = switched(layer, &edited, kind, on);
                }
                if let Some(e) = edited.iter_mut().find(|e| e.kind.effect_type() == kind && e.enabled) {
                    uare_ui::controls::sub_card(ui, |ui| params(ui, &mut e.kind, &mut pick_shadow));
                }
            }
        },
    );
    for e in &mut edited {
        e.kind = e.kind.clamped();
    }
    if edited != effects {
        app.execute_ui_edit(vec![Box::new(SetEffects::new("эффект", layer, edited))]);
    }
    if pick_shadow {
        crate::picker::open_shadow(app, layer);
    }
}

fn slider<'a>(value: &'a mut f32, range: std::ops::RangeInclusive<f32>, suffix: &str) -> uare_ui::number::Slider<'a> {
    uare_ui::number::Slider::new(value, range).suffix(suffix).fixed_decimals(0).clamping(egui::SliderClamping::Edits)
}

/// Поля параметров эффекта.
fn params(ui: &mut egui::Ui, kind: &mut EffectKind, pick_shadow: &mut bool) {
    match kind {
        EffectKind::HueSaturation { hue, saturation, lightness } => {
            widgets::prop_row(ui, tr("Тон"), |ui| ui.add(slider(hue, -180.0..=180.0, " °")));
            widgets::prop_row(ui, tr("Насыщенность"), |ui| {
                ui.add(slider(saturation, -100.0..=100.0, " %"))
            });
            widgets::prop_row(ui, tr("Светлота"), |ui| ui.add(slider(lightness, -100.0..=100.0, " %")));
        }
        EffectKind::BrightnessContrast { brightness, contrast } => {
            widgets::prop_row(ui, tr_ctx("Яркость|эффект"), |ui| {
                ui.add(slider(brightness, -100.0..=100.0, " %"))
            });
            widgets::prop_row(ui, tr("Контраст"), |ui| ui.add(slider(contrast, -100.0..=100.0, " %")));
        }
        EffectKind::Noise { amount, distribution, monochromatic, .. } => {
            widgets::prop_row(ui, tr("Количество"), |ui| ui.add(slider(amount, 0.0..=100.0, " %")));
            widgets::prop_row(ui, tr("Распределение"), |ui| {
                let opts = NoiseDistribution::ALL.map(|d| (d, tr(d.label())));
                uare_ui::controls::segmented_grid(ui, distribution, &opts);
            });
            widgets::prop_row(ui, tr("Цвет"), |ui| {
                uare_ui::controls::segmented_grid(
                    ui,
                    monochromatic,
                    &[(false, tr("Цветной")), (true, tr("Монохромный"))],
                );
            });
        }
        EffectKind::Blur { radius } | EffectKind::BackdropBlur { radius } => {
            widgets::prop_row(ui, tr("Радиус"), |ui| ui.add(slider(radius, 0.0..=100.0, " px")));
        }
        EffectKind::Shadow { color, opacity, angle, distance, blur } => {
            // образец как у «Заливки»: щелчок открывает общее окно «Цвет»
            widgets::prop_row(ui, tr("Цвет"), |ui| {
                let size = egui::vec2(uare_ui::widgets::field_box_w(ui), uare_ui::theme::FIELD_H);
                let (rect, response) = ui.allocate_exact_size(size, egui::Sense::click());
                crate::color::paint_swatch(ui.painter(), rect, Some([color.r, color.g, color.b, color.a]), 4.0);
                let p = uare_ui::theme::p();
                ui.painter().rect_stroke(rect, 4.0, egui::Stroke::new(1.0, p.button_stroke), egui::StrokeKind::Outside);
                if response.on_hover_text(tr("Выбрать цвет…")).clicked() {
                    *pick_shadow = true;
                }
            });
            widgets::prop_row(ui, tr("Сила"), |ui| ui.add(slider(opacity, 0.0..=100.0, " %")));
            widgets::prop_row(ui, tr("Угол"), |ui| ui.add(slider(angle, -180.0..=180.0, " °")));
            widgets::prop_row(ui, tr("Смещение"), |ui| ui.add(slider(distance, 0.0..=100.0, " px")));
            widgets::prop_row(ui, tr("Размытие"), |ui| ui.add(slider(blur, 0.0..=100.0, " px")));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ud_model::History;
    use ud_model::command::AddNode;

    #[test]
    fn switching_keeps_settings_and_undo_restores_list() {
        let mut doc = Document::default();
        let mut history = History::default();
        let layer = doc.layers()[0];
        let on = switched(layer, doc.node(layer).unwrap().effects(), EffectType::Blur, true);
        history.execute(&mut doc, Box::new(SetEffects::new("", layer, on))).unwrap();
        let mut list = doc.node(layer).unwrap().effects().to_vec();
        list[0].kind = EffectKind::Blur { radius: 9.0 };
        let off = switched(layer, &list, EffectType::Blur, false);
        assert!(!off[0].enabled, "switching off keeps the effect");
        let again = switched(layer, &off, EffectType::Blur, true);
        assert_eq!(again.len(), 1);
        assert_eq!(again[0].kind, EffectKind::Blur { radius: 9.0 }, "settings survive");
        let cmd = command(&doc, EffectAction::RemoveAll(layer)).unwrap();
        history.execute(&mut doc, cmd).unwrap();
        assert!(doc.node(layer).unwrap().effects().is_empty());
        history.undo(&mut doc).unwrap();
        assert_eq!(doc.node(layer).unwrap().effects().len(), 1);
    }

    #[test]
    fn effects_only_for_layers_and_folders() {
        let mut doc = Document::default();
        let layer = doc.layers()[0];
        let mut add = AddNode::new("", ud_model::Node::group("g"), Some(layer), None);
        add.apply(&mut doc).unwrap();
        let group = add.created().unwrap();
        assert!(command(&doc, EffectAction::RemoveAll(group)).is_none());
        let mut forced = SetEffects::new("", group, vec![Effect::new(EffectType::Noise.default_kind(0))]);
        assert!(forced.apply(&mut doc).is_err());
    }

    #[test]
    fn noise_seeds_differ() {
        let id = Document::default().layers()[0];
        assert_ne!(noise_seed(id, 0), noise_seed(id, 1));
    }
}
