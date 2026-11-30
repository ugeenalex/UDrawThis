//! Панели интерфейса: меню, инструменты, слои, свойства, строка состояния.
//! Любое изменение документа отсюда идёт командой через `UDrawApp`.

use crate::app::UDrawApp;
use crate::file_actions::PendingAction;
use crate::i18n::{Language, tf, tr, tr_msg};
use crate::icons;
use crate::theme::{self, LAYER_COLORS, Theme};
use crate::toolbox::ToolKind;
use crate::widgets::{self, PANEL_MARGIN};
use eframe::egui::{self, RichText, Vec2};
use ud_model::command::{AddNode, MoveNode, RemoveNode, SetCanvas, SetNodeProps, SetStyle};
use ud_model::{BlendMode, Canvas, Command, Node, NodeId, NodeProps, Paint, Rgba, StrokeStyle, Style};

/// Шаги масштаба интерфейса в меню «Настройки».
const UI_SCALES: [f32; 7] = [0.8, 0.9, 1.0, 1.1, 1.25, 1.5, 1.75];

/// Состояние панели слоёв между кадрами.
#[derive(Debug, Default)]
pub struct LayersPanel {
    renaming: Option<(NodeId, String)>,
    canvas_edit: Option<(u32, u32)>,
}

/// Пункт меню с сочетанием клавиш справа.
fn menu_item(ui: &mut egui::Ui, text: &str, shortcut: &str) -> bool {
    ui.add(egui::Button::new(tr(text)).shortcut_text(shortcut)).clicked()
}

pub fn menu_bar(app: &mut UDrawApp, ui: &mut egui::Ui) {
    egui::MenuBar::new().ui(ui, |ui| {
        ui.menu_button(tr("Файл"), |ui| {
            if menu_item(ui, "Новый", "Ctrl+N") {
                app.request(PendingAction::New);
            }
            if menu_item(ui, "Открыть…", "Ctrl+O") {
                app.request(PendingAction::Open);
            }
            ui.separator();
            if menu_item(ui, "Сохранить", "Ctrl+S") {
                app.save();
            }
            if menu_item(ui, "Сохранить как…", "Ctrl+Shift+S") {
                app.save_as();
            }
            ui.separator();
            if menu_item(ui, "Экспорт в UKeyAnimate (.ukey)…", "") {
                app.export_ukey_as();
            }
            let update = app.doc.doc.export.ukey.as_ref().map_or_else(
                || tr("Обновить в UKeyAnimate").to_owned(),
                |p| tf("Обновить {}", &[&p.file_name().unwrap_or_default().to_string_lossy()]),
            );
            if ui.add(egui::Button::new(update).shortcut_text("Ctrl+E")).clicked() {
                app.update_ukey_export();
            }
            if menu_item(ui, "Экспорт PNG по слоям…", "") {
                app.export_png_layers();
            }
            ui.separator();
            if menu_item(ui, "Выход", "") {
                ui.ctx().send_viewport_cmd(egui::ViewportCommand::Close);
            }
        });
        ui.menu_button(tr("Правка"), |ui| {
            let undo = app.doc.history.undo_label().map(|l| tf("Отменить {}", &[&tr(l)]));
            let enabled = undo.is_some();
            let text = undo.unwrap_or_else(|| tr("Отменить").to_owned());
            if ui.add_enabled(enabled, egui::Button::new(text).shortcut_text("Ctrl+Z")).clicked() {
                app.undo();
            }
            let redo = app.doc.history.redo_label().map(|l| tf("Повторить {}", &[&tr(l)]));
            let enabled = redo.is_some();
            let text = redo.unwrap_or_else(|| tr("Повторить").to_owned());
            if ui.add_enabled(enabled, egui::Button::new(text).shortcut_text("Ctrl+Shift+Z")).clicked() {
                app.redo();
            }
        });
        ui.menu_button(tr("Вид"), |ui| {
            if menu_item(ui, "Приблизить", "Ctrl++") {
                app.zoom_canvas(1.25);
            }
            if menu_item(ui, "Отдалить", "Ctrl+−") {
                app.zoom_canvas(0.8);
            }
            if menu_item(ui, "Масштаб 100 %", "Ctrl+1") {
                app.zoom_canvas(1.0 / app.canvas.view.zoom);
            }
            if menu_item(ui, "Вписать холст", "Ctrl+0") {
                app.canvas.fit_requested = true;
            }
        });
        ui.menu_button(tr("Настройки"), |ui| settings_menu(app, ui));
    });
}

fn settings_menu(app: &mut UDrawApp, ui: &mut egui::Ui) {
    let ctx = ui.ctx().clone();
    let config = app.config;
    ui.menu_button(tr("Масштаб интерфейса"), |ui| {
        for scale in UI_SCALES {
            let label = format!("{:.0} %", scale * 100.0);
            if ui.add(egui::Button::selectable((config.ui_scale - scale).abs() < 0.01, label)).clicked() {
                app.update_config(&ctx, |c| c.ui_scale = scale);
            }
        }
    });
    ui.menu_button(tr("Тема"), |ui| {
        for (theme, name) in [(Theme::Dark, "Тёмная"), (Theme::Light, "Светлая")] {
            if ui.add(egui::Button::selectable(config.theme == theme, tr(name))).clicked() {
                app.update_config(&ctx, |c| c.theme = theme);
            }
        }
    });
    ui.menu_button(tr("Язык"), |ui| {
        for lang in [Language::Ru, Language::En] {
            if ui.add(egui::Button::selectable(config.language == lang, lang.native_name())).clicked() {
                app.update_config(&ctx, |c| c.language = lang);
            }
        }
    });
}

pub fn toolbar(app: &mut UDrawApp, ui: &mut egui::Ui) {
    ui.spacing_mut().item_spacing = Vec2::splat(4.0);
    ui.vertical_centered(|ui| {
        for kind in ToolKind::ALL {
            if matches!(kind, ToolKind::Pencil | ToolKind::Rectangle | ToolKind::Fill) {
                ui.add_space(6.0);
            }
            if widgets::tool_button(ui, kind.icon(), app.tools.kind() == kind, &kind.tooltip()).clicked() {
                app.set_tool(kind);
            }
        }
    });
}

pub fn layers(app: &mut UDrawApp, ui: &mut egui::Ui) {
    widgets::panel_header(ui, tr("Слои"));
    let doc = &app.doc.doc;
    let mut commands: Vec<Box<dyn Command>> = Vec::new();
    let position = app.active_layer.and_then(|a| doc.layers().iter().position(|&l| l == a));
    let count = doc.layers().len();

    // Кнопки слоёв — строкой под заголовком, справа.
    ui.allocate_ui_with_layout(
        Vec2::new(ui.available_width(), theme::ROW_HEIGHT),
        egui::Layout::right_to_left(egui::Align::Center),
        |ui| {
            ui.add_space(PANEL_MARGIN - 4.0);
            if widgets::icon_button(ui, icons::DOWN, position.is_some_and(|p| p > 0), tr("Ниже")).clicked()
                && let (Some(id), Some(p)) = (app.active_layer, position)
            {
                commands.push(Box::new(MoveNode::new(id, p - 1)));
            }
            if widgets::icon_button(ui, icons::UP, position.is_some_and(|p| p + 1 < count), tr("Выше")).clicked()
                && let (Some(id), Some(p)) = (app.active_layer, position)
            {
                commands.push(Box::new(MoveNode::new(id, p + 1)));
            }
            let can_delete = app.active_layer.is_some() && count > 1;
            if widgets::icon_button(ui, icons::TRASH, can_delete, tr("Удалить слой")).clicked()
                && let Some(id) = app.active_layer
            {
                commands.push(Box::new(RemoveNode::new(id)));
            }
            if widgets::icon_button(ui, icons::PLUS, true, tr("Новый слой над активным")).clicked()
            {
                let index = position.map(|i| i + 1);
                let name = doc.unique_layer_name(tr("Слой"));
                commands.push(Box::new(AddNode::new("новый слой", Node::layer(name), None, index)));
            }
        },
    );

    let panel = &mut app.layers_panel;
    egui::ScrollArea::vertical().id_salt("layers-list").max_height(ui.available_height() * 0.6).show(ui, |ui| {
        ui.spacing_mut().item_spacing.y = 0.0;
        for (index, &id) in doc.layers().iter().enumerate().rev() {
            let Some(node) = doc.node(id) else { continue };
            let props = node.props();
            let active = app.active_layer == Some(id);
            let (rect, response) = widgets::list_row(ui);
            widgets::paint_list_row(ui, rect, response.hovered(), active, LAYER_COLORS[index % LAYER_COLORS.len()]);

            let icon_rect = |slot: f32| {
                egui::Rect::from_center_size(rect.left_center() + Vec2::new(20.0 + slot * 24.0, 0.0), Vec2::splat(24.0))
            };
            let eye = ui.interact(icon_rect(0.0), response.id.with("eye"), egui::Sense::click());
            let eye_icon = if props.visible { icons::EYE } else { icons::EYE_OFF };
            widgets::paint_icon_button(ui, icon_rect(0.0), eye_icon, true, props.visible, &eye);
            if eye.on_hover_text(tr("Видимость")).clicked() {
                commands.push(set_props(id, &props, |p| p.visible = !props.visible));
            }
            let lock = ui.interact(icon_rect(1.0), response.id.with("lock"), egui::Sense::click());
            let lock_icon = if props.locked { icons::LOCK } else { icons::LOCK_OPEN };
            widgets::paint_icon_button(ui, icon_rect(1.0), lock_icon, true, props.locked, &lock);
            if lock.on_hover_text(tr("Блокировка")).clicked() {
                commands.push(set_props(id, &props, |p| p.locked = !props.locked));
            }

            let text_rect = egui::Rect::from_min_max(rect.min + Vec2::new(64.0, 0.0), rect.max - Vec2::new(8.0, 0.0));
            match &mut panel.renaming {
                Some((rid, text)) if *rid == id => {
                    let edit = ui.put(text_rect.shrink2(Vec2::new(0.0, 4.0)), egui::TextEdit::singleline(text));
                    edit.request_focus();
                    if edit.lost_focus() {
                        let name = text.trim().to_owned();
                        if !name.is_empty() && name != props.name && !ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                            commands.push(set_props(id, &props, |p| p.name = name));
                        }
                        panel.renaming = None;
                    }
                }
                _ => {
                    let p = theme::palette(ui.ctx());
                    let painter = ui.painter_at(text_rect);
                    let font = egui::FontId::proportional(theme::TEXT_SIZE);
                    painter.text(text_rect.left_center(), egui::Align2::LEFT_CENTER, &props.name, font.clone(), p.text);
                    painter.text(
                        text_rect.right_center(),
                        egui::Align2::RIGHT_CENTER,
                        node.children().len().to_string(),
                        font,
                        p.text_weak,
                    );
                    let response = response.on_hover_text(tr("Двойной клик — переименовать"));
                    if response.clicked() {
                        app.active_layer = Some(id);
                    }
                    if response.double_clicked() {
                        panel.renaming = Some((id, props.name.clone()));
                    }
                }
            }
        }
    });

    let mut opacity_edit = None;
    if let Some(id) = app.active_layer
        && let Some(node) = doc.node(id)
    {
        let props = node.props();
        ui.add_space(6.0);
        widgets::panel_body(ui, |ui| {
            widgets::prop_row(ui, tr("Прозрачность"), |ui| {
                let mut opacity = props.opacity * 100.0;
                let response = ui.add(egui::Slider::new(&mut opacity, 0.0..=100.0).suffix(" %").fixed_decimals(0));
                if response.changed() {
                    opacity_edit = Some(set_props(id, &props, |p| p.opacity = opacity / 100.0));
                }
            });
            widgets::prop_row(ui, tr("Наложение"), |ui| {
                let mut blend = props.blend;
                egui::ComboBox::from_id_salt("blend").selected_text(tr(blend.label())).show_ui(ui, |ui| {
                    for mode in BlendMode::ALL {
                        ui.selectable_value(&mut blend, mode, tr(mode.label()));
                    }
                });
                if blend != props.blend {
                    commands.push(set_props(id, &props, |p| p.blend = blend));
                }
            });
        });
    }

    app.execute_all(commands, None);
    // Прозрачность ползунком: один шаг истории на весь жест.
    if let Some(cmd) = opacity_edit {
        app.execute_ui_edit(vec![cmd]);
    }
}

fn set_props(id: NodeId, current: &NodeProps, edit: impl FnOnce(&mut NodeProps)) -> Box<dyn Command> {
    let mut props = current.clone();
    edit(&mut props);
    Box::new(SetNodeProps::new(id, props))
}

/// Правая панель: инструмент, оформление, кисти; внизу — настройки проекта.
pub fn properties(app: &mut UDrawApp, ui: &mut egui::Ui) {
    let palette = theme::palette(ui.ctx());
    egui::Panel::bottom("project-settings").frame(egui::Frame::new().fill(palette.panel)).resizable(false).show(
        ui,
        |ui| {
            widgets::panel_body(ui, |ui| {
                widgets::section(ui, "project", tr("Настройки проекта"), |_| {}, |ui| project_settings(app, ui));
            });
        },
    );
    widgets::panel_header(ui, tr("Свойства"));
    egui::ScrollArea::vertical().id_salt("properties").show(ui, |ui| {
        widgets::panel_body(ui, |ui| {
            if app.tools.kind() == ToolKind::Pencil {
                widgets::section(
                    ui,
                    "tool",
                    tr(app.tools.kind().name()),
                    |_| {},
                    |ui| {
                        widgets::prop_row(ui, tr("Сглаживание"), |ui| {
                            let mut percent = app.settings.smoothing * 100.0;
                            if ui
                                .add(egui::Slider::new(&mut percent, 0.0..=100.0).suffix(" %").fixed_decimals(0))
                                .changed()
                            {
                                app.settings.smoothing = percent / 100.0;
                            }
                        });
                    },
                );
            }
            let title = if app.selection.is_empty() {
                tr("Оформление").to_owned()
            } else {
                tf("Оформление: выделено {}", &[&app.selection.len()])
            };
            widgets::section(ui, "appearance", &title, |_| {}, |ui| appearance(app, ui));
            crate::brushes::section(app, ui);
        });
    });
}

/// Поля оформления, которые правит панель.
#[derive(Clone, Copy, PartialEq)]
struct Appearance {
    stroke: bool,
    stroke_color: [f32; 4],
    width: f64,
    fill: bool,
    fill_color: [f32; 4],
}

fn rgba([r, g, b, a]: [f32; 4]) -> Paint {
    Paint::Solid(Rgba::new(r, g, b, a))
}

fn components(paint: Paint) -> [f32; 4] {
    let Paint::Solid(c) = paint;
    [c.r, c.g, c.b, c.a]
}

impl Appearance {
    /// Оформление фигуры; выключенные цвета берутся из настроек, чтобы включение не давало чёрный.
    fn of(style: &Style, fallback: &Self) -> Self {
        Self {
            stroke: style.stroke.is_some(),
            stroke_color: style.stroke.map_or(fallback.stroke_color, |s| components(s.paint)),
            width: style.stroke.map_or(fallback.width, |s| s.width),
            fill: style.fill.is_some(),
            fill_color: style.fill.map_or(fallback.fill_color, components),
        }
    }

    /// Переносит на стиль только поля, изменённые относительно `before`.
    fn apply_diff(&self, before: &Self, style: &mut Style, template: StrokeStyle) {
        if self.fill != before.fill || self.fill_color != before.fill_color {
            style.fill = self.fill.then(|| rgba(self.fill_color));
        }
        if self.stroke != before.stroke {
            style.stroke = self.stroke.then(|| StrokeStyle {
                paint: rgba(self.stroke_color),
                width: self.width,
                ..style.stroke.unwrap_or(template)
            });
        }
        if let Some(stroke) = &mut style.stroke {
            if self.stroke_color != before.stroke_color {
                stroke.paint = rgba(self.stroke_color);
            }
            if (self.width - before.width).abs() > f64::EPSILON {
                stroke.width = self.width;
            }
        }
    }
}

/// Обводка и заливка: у выделенных фигур, а без выделения — для новых.
/// Правка выделенного становится и стилем новых фигур, как в Illustrator.
fn appearance(app: &mut UDrawApp, ui: &mut egui::Ui) {
    let s = &app.settings;
    let defaults = Appearance {
        stroke: s.stroke_enabled,
        stroke_color: s.stroke_color,
        width: s.stroke_width,
        fill: s.fill_enabled,
        fill_color: s.fill_color,
    };
    let shown_style = app.selection.first().and_then(|&id| app.doc.doc.shape(id)).map(|(_, style)| *style);
    let before = shown_style.map_or(defaults, |style| Appearance::of(&style, &defaults));
    let mut edit = before;

    widgets::prop_row(ui, tr("Обводка"), |ui| {
        ui.checkbox(&mut edit.stroke, "");
        ui.color_edit_button_rgba_unmultiplied(&mut edit.stroke_color);
    });
    widgets::prop_row(ui, tr("Толщина"), |ui| {
        ui.add(egui::Slider::new(&mut edit.width, 0.5..=100.0).logarithmic(true).suffix(" px").max_decimals(1));
    });
    widgets::prop_row(ui, tr("Заливка"), |ui| {
        ui.checkbox(&mut edit.fill, "");
        ui.color_edit_button_rgba_unmultiplied(&mut edit.fill_color);
    });
    if app.selection.is_empty() {
        widgets::hint(ui, tr("Без выделения — оформление новых фигур"));
    }
    if edit == before {
        return;
    }

    let s = &mut app.settings;
    s.stroke_enabled = edit.stroke;
    s.stroke_color = edit.stroke_color;
    s.stroke_width = edit.width;
    s.fill_enabled = edit.fill;
    s.fill_color = edit.fill_color;
    let template = app.settings.style(&app.doc.doc).stroke.unwrap_or_default();
    let commands: Vec<Box<dyn Command>> = app
        .selection
        .iter()
        .filter(|&&id| app.doc.doc.is_editable(id))
        .filter_map(|&id| {
            let mut style = *app.doc.doc.shape(id)?.1;
            edit.apply_diff(&before, &mut style, template);
            Some(Box::new(SetStyle::new(id, style)) as Box<dyn Command>)
        })
        .collect();
    if !commands.is_empty() {
        app.execute_ui_edit(commands);
    }
}

fn project_settings(app: &mut UDrawApp, ui: &mut egui::Ui) {
    let canvas = app.doc.doc.canvas;
    let (mut w, mut h) = app.layers_panel.canvas_edit.unwrap_or((canvas.width, canvas.height));
    widgets::prop_row(ui, tr("Размер"), |ui| {
        ui.add(egui::DragValue::new(&mut w).range(1..=8192).prefix("W ").suffix(" px"));
        ui.add(egui::DragValue::new(&mut h).range(1..=8192).prefix("H ").suffix(" px"));
    });
    app.layers_panel.canvas_edit = Some((w, h));
    let changed = (w, h) != (canvas.width, canvas.height);
    widgets::prop_row(ui, tr("Фон"), |ui| {
        let mut transparent = canvas.background.is_none();
        if ui.checkbox(&mut transparent, tr("прозрачный")).changed() {
            let background = (!transparent).then_some(Rgba::WHITE);
            app.execute(Box::new(SetCanvas::new(Canvas { background, ..canvas })));
        }
        if changed && ui.button(tr("Применить")).clicked() {
            app.execute(Box::new(SetCanvas::new(Canvas { width: w, height: h, ..canvas })));
            app.canvas.fit_requested = true;
        }
    });
    widgets::hint(ui, tr("Размер холста = размер PNG каждого слоя при экспорте"));
}

pub fn status_bar(app: &mut UDrawApp, ui: &mut egui::Ui) {
    let p = theme::palette(ui.ctx());
    ui.horizontal(|ui| {
        let hint = app
            .tools
            .current_ref()
            .map_or_else(|| tr("Перетаскивайте холст").to_owned(), |t| tr_msg(t.hint()).into_owned());
        if app.status.text.is_empty() {
            ui.label(RichText::new(hint).color(p.text_weak));
        } else {
            let color = if app.status.is_error { ui.visuals().error_fg_color } else { p.text_weak };
            ui.label(RichText::new(tr_msg(&app.status.text)).color(color)).on_hover_text(hint);
        }
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.label(RichText::new(format!("{:.0} %", app.canvas.view.zoom * 100.0)).color(p.text_weak));
            ui.label(RichText::new(tr(app.canvas.backend().label())).color(p.text_weak))
                .on_hover_text(tr("Чем рисуется холст"));
            if let Some(pos) = app.canvas.cursor_doc {
                ui.label(RichText::new(format!("X {:.0}  Y {:.0}", pos.x, pos.y)).color(p.text_weak).monospace());
            }
            if !app.status.text.is_empty()
                && widgets::icon_button(ui, icons::CLOSE, true, tr("Скрыть сообщение")).clicked()
            {
                app.status.text.clear();
            }
        });
    });
}
