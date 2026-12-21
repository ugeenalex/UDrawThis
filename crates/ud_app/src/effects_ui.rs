//! Эффекты слоёв и папок в интерфейсе: пункты контекстного меню строки
//! «Слоёв», строки эффектов под слоем и окно настройки эффекта.
//!
//! Эффекты добавляются только слоям и папкам (правой кнопкой по строке)
//! и действуют на всё, что в них вложено. Любая правка — команда
//! [`SetEffects`] со всем новым списком: отмена возвращает список целиком.

use crate::app::UDrawApp;
use crate::i18n::{tr, tr_ctx};
use crate::icons;
use crate::theme::{self, ROW_HEIGHT};
use crate::widgets;
use eframe::egui::{self, Pos2, Rect, Sense, Stroke, Vec2};
use ud_model::command::SetEffects;
use ud_model::{Command, Document, Effect, EffectKind, EffectType, NodeId, NoiseDistribution};

/// Эффект в списке узла.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct EffectRef {
    pub node: NodeId,
    pub index: usize,
}

/// Что пользователь сделал с эффектами в панели «Слои».
#[derive(Clone, Copy, Debug)]
pub enum EffectAction {
    Add(NodeId, EffectType),
    Toggle(EffectRef),
    Remove(EffectRef),
    RemoveAll(NodeId),
    Open(EffectRef),
}

/// Команда для действия; `None` — действие не меняет документ (открыть окно).
#[must_use]
pub fn command(doc: &Document, action: EffectAction) -> Option<Box<dyn Command>> {
    let list = |id: NodeId| doc.node(id).filter(|n| n.is_layer()).map(|n| n.effects().to_vec());
    let (label, id, effects) = match action {
        EffectAction::Add(id, kind) => {
            let mut effects = list(id)?;
            effects.push(Effect::new(kind.default_kind(noise_seed(id, effects.len()))));
            ("эффект", id, effects)
        }
        EffectAction::Toggle(r) => {
            let mut effects = list(r.node)?;
            let fx = effects.get_mut(r.index)?;
            fx.enabled = !fx.enabled;
            ("эффект", r.node, effects)
        }
        EffectAction::Remove(r) => {
            let mut effects = list(r.node)?;
            (r.index < effects.len()).then(|| effects.remove(r.index))?;
            ("удаление эффекта", r.node, effects)
        }
        EffectAction::RemoveAll(id) => ("удаление эффектов", id, Vec::new()),
        EffectAction::Open(_) => return None,
    };
    Some(Box::new(SetEffects::new(label, id, effects)))
}

/// Зерно шума: разное у слоёв и у нескольких шумов одного слоя, но стабильное.
#[allow(clippy::cast_possible_truncation)]
fn noise_seed(id: NodeId, index: usize) -> u32 {
    (id.raw() as u32).wrapping_mul(0x9E37_79B9) ^ (index as u32).wrapping_mul(0x85EB_CA6B)
}

/// Пункты эффектов в контекстном меню строки слоя или папки.
pub fn layer_menu(ui: &mut egui::Ui, doc: &Document, id: NodeId, actions: &mut Vec<EffectAction>) {
    let Some(node) = doc.node(id).filter(|n| n.is_layer()) else { return };
    ui.menu_button(tr("Добавить эффект"), |ui| {
        for kind in EffectType::ALL {
            if ui.button(format!("{}…", tr(kind.label()))).clicked() {
                actions.push(EffectAction::Add(id, kind));
            }
        }
    });
    if !node.effects().is_empty() && ui.button(tr("Удалить все эффекты")).clicked() {
        actions.push(EffectAction::RemoveAll(id));
    }
}

/// Строки эффектов под строкой слоя: глаз включает эффект, щелчок открывает
/// настройку, корзина (видна под курсором) удаляет.
pub fn effect_rows(
    ui: &mut egui::Ui,
    doc: &Document,
    id: NodeId,
    indent: f32,
    eye_column: f32,
    open: Option<EffectRef>,
    actions: &mut Vec<EffectAction>,
) {
    let Some(node) = doc.node(id) else { return };
    let palette = theme::palette(ui.ctx());
    for (index, fx) in node.effects().iter().enumerate() {
        let r = EffectRef { node: id, index };
        let size = Vec2::new(ui.available_width(), ROW_HEIGHT - 4.0);
        let (rect, response) = ui.allocate_exact_size(size, Sense::click());
        let fill = if open == Some(r) {
            palette.selection
        } else if response.hovered() {
            palette.row_hover
        } else {
            palette.panel
        };
        ui.painter().rect_filled(rect, 0.0, fill);
        ui.painter().hline(rect.x_range(), rect.bottom() - 0.5, Stroke::new(1.0, palette.bg));

        let eye_rect =
            Rect::from_center_size(rect.left_center() + Vec2::new(eye_column / 2.0 + 2.0, 0.0), Vec2::splat(22.0));
        let eye = ui.interact(eye_rect, response.id.with("eye"), Sense::click());
        let icon = if fx.enabled { icons::EYE } else { icons::EYE_OFF };
        widgets::paint_icon_button(ui, eye_rect, icon, true, fx.enabled, &eye);
        if eye.on_hover_text(tr("Включить или выключить эффект")).clicked() {
            actions.push(EffectAction::Toggle(r));
        }
        ui.painter().vline(rect.left() + eye_column + 4.0, rect.y_range(), Stroke::new(1.0, palette.bg));

        // Чуть правее имени слоя: эффект читается как его часть, а не как вложенный слой.
        let x = rect.left() + eye_column + 18.0 + indent;
        let mark = Rect::from_center_size(Pos2::new(x + 8.0, rect.center().y), Vec2::splat(theme::ICON_SIZE));
        let tint = if fx.enabled { palette.accent } else { palette.text_weak };
        egui::Image::new(icons::EFFECTS).tint(tint).paint_at(ui, mark);

        let trash_rect = Rect::from_center_size(rect.right_center() - Vec2::new(20.0, 0.0), Vec2::splat(22.0));
        let trash = ui.interact(trash_rect, response.id.with("trash"), Sense::click());
        let show_trash = response.hovered() || trash.hovered();
        if show_trash {
            widgets::paint_icon_button(ui, trash_rect, icons::TRASH, true, true, &trash);
        }
        if trash.on_hover_text(tr("Удалить эффект")).clicked() {
            actions.push(EffectAction::Remove(r));
        }

        // Корзина видна только под курсором: без неё подпись занимает строку до края.
        let text_right = if show_trash { trash_rect.left() } else { rect.right() - 6.0 };
        let text_rect = Rect::from_min_max(Pos2::new(x + 22.0, rect.top()), Pos2::new(text_right, rect.bottom()));
        let color = if fx.enabled && node.visible { palette.text } else { palette.text_weak };
        ui.painter_at(text_rect).text(
            text_rect.left_center(),
            egui::Align2::LEFT_CENTER,
            tr(fx.kind.effect_type().label()),
            egui::FontId::proportional(theme::TEXT_SIZE),
            color,
        );

        let response = response.on_hover_text(tr("Щелчок — настроить эффект"));
        if response.clicked() {
            actions.push(EffectAction::Open(r));
        }
        response.context_menu(|ui| {
            if ui.button(tr("Настроить…")).clicked() {
                actions.push(EffectAction::Open(r));
            }
            let toggle = if fx.enabled { tr("Выключить") } else { tr("Включить") };
            if ui.button(toggle).clicked() {
                actions.push(EffectAction::Toggle(r));
            }
            if ui.button(tr("Удалить эффект")).clicked() {
                actions.push(EffectAction::Remove(r));
            }
        });
    }
}

/// Окно настройки открытого эффекта. Пока тянут ползунок — один шаг истории.
pub fn window(app: &mut UDrawApp, ctx: &egui::Context) {
    let Some(r) = app.layers_panel.effect_editor else { return };
    let doc = &app.doc.doc;
    let Some((node_name, effect)) =
        doc.node(r.node).and_then(|n| n.effects().get(r.index).map(|fx| (n.name.clone(), *fx)))
    else {
        // Эффект удалили или отменили его добавление: окно закрывается.
        app.layers_panel.effect_editor = None;
        return;
    };

    let mut open = true;
    let mut edited = effect;
    let mut remove = false;
    let anchor = ctx.content_rect();
    // слой — в заголовке окна, не отдельной строкой
    egui::Window::new(format!("{} — {node_name}", tr(effect.kind.effect_type().label())))
        .id(egui::Id::unique("effect-editor"))
        .open(&mut open)
        .collapsible(false)
        .resizable(false)
        .min_width(320.0)
        .pivot(egui::Align2::RIGHT_TOP)
        .default_pos(Pos2::new(anchor.right() - 340.0, anchor.top() + 80.0))
        .show(ctx, |ui| {
            ui.spacing_mut().slider_width = 150.0;
            params(ui, &mut edited.kind);
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                ui.add(uare_ui::controls::Switch::new(&mut edited.enabled, tr("Включён")));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.button(tr("Удалить")).clicked() {
                        remove = true;
                    }
                    if ui.button(tr("Сбросить")).on_hover_text(tr("Вернуть значения по умолчанию")).clicked()
                    {
                        let seed = match effect.kind {
                            EffectKind::Noise { seed, .. } => seed,
                            _ => 0,
                        };
                        edited.kind = effect.kind.effect_type().default_kind(seed);
                    }
                });
            });
        });

    if remove {
        if let Some(cmd) = command(&app.doc.doc, EffectAction::Remove(r)) {
            app.execute_all(vec![cmd], None);
        }
        app.layers_panel.effect_editor = None;
        return;
    }
    edited.kind = edited.kind.clamped();
    if edited != effect {
        let mut effects = app.doc.doc.node(r.node).map(|n| n.effects().to_vec()).unwrap_or_default();
        if let Some(slot) = effects.get_mut(r.index) {
            *slot = edited;
            app.execute_ui_edit(vec![Box::new(SetEffects::new("эффект", r.node, effects))]);
        }
    }
    if !open {
        app.layers_panel.effect_editor = None;
    }
}

fn slider<'a>(value: &'a mut f32, range: std::ops::RangeInclusive<f32>, suffix: &str) -> uare_ui::number::Slider<'a> {
    uare_ui::number::Slider::new(value, range).suffix(suffix).fixed_decimals(0).clamping(egui::SliderClamping::Edits)
}

/// Поля параметров эффекта.
fn params(ui: &mut egui::Ui, kind: &mut EffectKind) {
    match kind {
        EffectKind::HueSaturation { hue, saturation, lightness } => {
            widgets::prop_row(ui, tr("Цветовой тон"), |ui| ui.add(slider(hue, -180.0..=180.0, " °")));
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
        EffectKind::Blur { radius } => {
            widgets::prop_row(ui, tr("Радиус"), |ui| ui.add(slider(radius, 0.0..=100.0, " px")));
        }
        EffectKind::Shadow { color, opacity, angle, distance, blur } => {
            widgets::prop_row(ui, tr("Цвет"), |ui| {
                let mut rgba = color.to_rgba8();
                if uare_ui::controls::color_swatch(ui, &mut rgba, true).changed() {
                    *color = ud_model::Rgba::from_rgba8(rgba);
                }
            });
            widgets::prop_row(ui, tr("Непрозрачность"), |ui| ui.add(slider(opacity, 0.0..=100.0, " %")));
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
    fn actions_edit_effects_and_undo_restores_list() {
        let mut doc = Document::default();
        let mut history = History::default();
        let layer = doc.layers()[0];
        let cmd = command(&doc, EffectAction::Add(layer, EffectType::Noise)).unwrap();
        history.execute(&mut doc, cmd).unwrap();
        let cmd = command(&doc, EffectAction::Add(layer, EffectType::HueSaturation)).unwrap();
        history.execute(&mut doc, cmd).unwrap();
        assert_eq!(doc.node(layer).unwrap().effects().len(), 2);
        let r = EffectRef { node: layer, index: 0 };
        let cmd = command(&doc, EffectAction::Toggle(r)).unwrap();
        history.execute(&mut doc, cmd).unwrap();
        assert!(!doc.node(layer).unwrap().effects()[0].enabled);
        let cmd = command(&doc, EffectAction::RemoveAll(layer)).unwrap();
        history.execute(&mut doc, cmd).unwrap();
        assert!(doc.node(layer).unwrap().effects().is_empty());
        history.undo(&mut doc).unwrap();
        assert_eq!(doc.node(layer).unwrap().effects().len(), 2);
        assert!(command(&doc, EffectAction::Remove(EffectRef { node: layer, index: 5 })).is_none());
    }

    #[test]
    fn effects_only_for_layers_and_folders() {
        let mut doc = Document::default();
        let layer = doc.layers()[0];
        let mut add = AddNode::new("", ud_model::Node::group("g"), Some(layer), None);
        add.apply(&mut doc).unwrap();
        let group = add.created().unwrap();
        assert!(command(&doc, EffectAction::Add(group, EffectType::Noise)).is_none());
        let mut forced = SetEffects::new("", group, vec![Effect::new(EffectType::Noise.default_kind(0))]);
        assert!(forced.apply(&mut doc).is_err());
    }

    #[test]
    fn noise_seeds_differ() {
        let id = Document::default().layers()[0];
        assert_ne!(noise_seed(id, 0), noise_seed(id, 1));
    }
}
