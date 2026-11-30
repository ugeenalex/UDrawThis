//! Панели интерфейса: меню, инструменты, слои, настройки, строка состояния.
//! Любое изменение документа отсюда идёт командой через `UDrawApp::execute`.

use crate::app::UDrawApp;
use crate::file_actions::PendingAction;
use crate::icons;
use crate::toolbox::ToolKind;
use eframe::egui::{self, Color32, RichText};
use ud_model::command::{AddNode, MoveNode, RemoveNode, SetCanvas, SetNodeProps, SetStyle};
use ud_model::{BlendMode, Canvas, Node, NodeId, NodeProps, Rgba};

/// Состояние панели слоёв между кадрами.
#[derive(Debug, Default)]
pub struct LayersPanel {
    renaming: Option<(NodeId, String)>,
    /// Прозрачность, которую сейчас тянут ползунком (команда — по отпусканию).
    opacity_drag: Option<(NodeId, f32)>,
    canvas_edit: Option<(u32, u32)>,
}

pub fn menu_bar(app: &mut UDrawApp, ui: &mut egui::Ui) {
    egui::MenuBar::new().ui(ui, |ui| {
        ui.menu_button("Файл", |ui| {
            if ui.add(egui::Button::new("Новый").shortcut_text("Ctrl+N")).clicked() {
                app.request(PendingAction::New);
            }
            if ui.add(egui::Button::new("Открыть…").shortcut_text("Ctrl+O")).clicked() {
                app.request(PendingAction::Open);
            }
            ui.separator();
            if ui.add(egui::Button::new("Сохранить").shortcut_text("Ctrl+S")).clicked() {
                app.save();
            }
            if ui.add(egui::Button::new("Сохранить как…").shortcut_text("Ctrl+Shift+S")).clicked() {
                app.save_as();
            }
            ui.separator();
            if ui.button("Экспорт в UKeyAnimate (.ukey)…").clicked() {
                app.export_ukey_as();
            }
            let update = app.doc.doc.export.ukey.as_ref().map_or_else(
                || "Обновить в UKeyAnimate".to_owned(),
                |p| format!("Обновить {}", p.file_name().unwrap_or_default().to_string_lossy()),
            );
            if ui.add(egui::Button::new(update).shortcut_text("Ctrl+E")).clicked() {
                app.update_ukey_export();
            }
            if ui.button("Экспорт PNG по слоям…").clicked() {
                app.export_png_layers();
            }
            ui.separator();
            if ui.button("Выход").clicked() {
                ui.ctx().send_viewport_cmd(egui::ViewportCommand::Close);
            }
        });
        ui.menu_button("Правка", |ui| {
            let undo = app.doc.history.undo_label().map(|l| format!("Отменить {l}"));
            if ui
                .add_enabled(
                    undo.is_some(),
                    egui::Button::new(undo.unwrap_or_else(|| "Отменить".into())).shortcut_text("Ctrl+Z"),
                )
                .clicked()
            {
                app.undo();
            }
            let redo = app.doc.history.redo_label().map(|l| format!("Повторить {l}"));
            if ui
                .add_enabled(
                    redo.is_some(),
                    egui::Button::new(redo.unwrap_or_else(|| "Повторить".into())).shortcut_text("Ctrl+Shift+Z"),
                )
                .clicked()
            {
                app.redo();
            }
        });
        ui.menu_button("Вид", |ui| {
            if ui.add(egui::Button::new("Вписать холст").shortcut_text("Ctrl+0")).clicked() {
                app.canvas.fit_requested = true;
            }
            if ui.button("Масштаб 100%").clicked() {
                let factor = 1.0 / app.canvas.view.zoom;
                app.canvas.view.zoom_at(factor, egui::Vec2::ZERO);
            }
        });
    });
}

pub fn toolbar(app: &mut UDrawApp, ui: &mut egui::Ui) {
    ui.add_space(6.0);
    ui.vertical_centered(|ui| {
        for kind in ToolKind::ALL {
            let selected = app.tools.kind() == kind;
            let image = icons::image(ui, kind.icon(), 20.0);
            let button = egui::Button::selectable(selected, image).min_size(egui::vec2(34.0, 34.0));
            if ui.add(button).on_hover_text(kind.title()).clicked() {
                app.set_tool(kind);
            }
        }
    });
}

pub fn tool_settings(app: &mut UDrawApp, ui: &mut egui::Ui) {
    let s = &mut app.settings;
    egui::Grid::new("tool-settings").num_columns(2).spacing([8.0, 6.0]).show(ui, |ui| {
        ui.checkbox(&mut s.stroke_enabled, "Обводка");
        ui.color_edit_button_rgba_unmultiplied(&mut s.stroke_color);
        ui.end_row();

        ui.label("Толщина");
        ui.add(egui::Slider::new(&mut s.stroke_width, 0.5..=100.0).logarithmic(true).suffix(" px"));
        ui.end_row();

        ui.checkbox(&mut s.fill_enabled, "Заливка");
        ui.color_edit_button_rgba_unmultiplied(&mut s.fill_color);
        ui.end_row();

        ui.label("Сглаживание");
        ui.add(egui::Slider::new(&mut s.smoothing, 0.0..=1.0))
            .on_hover_text("Для карандаша: 0 — как есть, 1 — максимально плавно");
        ui.end_row();
    });
    ui.horizontal(|ui| {
        ui.add(icons::image(ui, icons::BRUSH, 16.0));
        ui.label("Кисть");
        let doc = &app.doc.doc;
        let name = |id: Option<ud_model::BrushId>| {
            id.and_then(|id| doc.brush(id)).map_or_else(|| "Простая обводка".to_owned(), |b| b.name.clone())
        };
        egui::ComboBox::from_id_salt("stroke-brush").selected_text(name(s.brush)).show_ui(ui, |ui| {
            ui.selectable_value(&mut s.brush, None, "Простая обводка");
            for (id, def) in doc.brushes() {
                ui.selectable_value(&mut s.brush, Some(id), &def.name);
            }
        });
    });
    if matches!(app.tools.kind(), ToolKind::Pen | ToolKind::BSpline) {
        ui.label(RichText::new("Заливка применяется к замкнутым кривым.").small().weak());
    }
    if app.tools.kind() == ToolKind::Fill {
        ui.label(RichText::new("Заливка берёт цвет заливки, Shift+клик — цвет обводки.").small().weak());
    }

    let selected: Vec<NodeId> = app.selection.iter().copied().filter(|&id| app.doc.doc.is_editable(id)).collect();
    if !selected.is_empty() {
        ui.separator();
        let text = format!("Применить к выделенному ({})", selected.len());
        if ui.button(text).on_hover_text("Задать выделенным фигурам обводку, заливку и кисть отсюда").clicked()
        {
            let style = app.settings.style(&app.doc.doc);
            let commands: Vec<Box<dyn ud_model::Command>> = selected
                .into_iter()
                .map(|id| Box::new(SetStyle::new(id, style)) as Box<dyn ud_model::Command>)
                .collect();
            app.execute_all(commands, None);
        }
    }
}

pub fn layers(app: &mut UDrawApp, ui: &mut egui::Ui) {
    let doc = &app.doc.doc;
    let layer_ids: Vec<NodeId> = doc.layers().iter().rev().copied().collect();
    let mut commands: Vec<Box<dyn ud_model::Command>> = Vec::new();
    let panel = &mut app.layers_panel;

    ui.horizontal(|ui| {
        if icons::button(ui, icons::PLUS, false, "Новый слой над активным").clicked() {
            let index = app.active_layer.and_then(|a| doc.layers().iter().position(|&l| l == a)).map(|i| i + 1);
            let name = doc.unique_layer_name("Слой");
            commands.push(Box::new(AddNode::new("новый слой", Node::layer(name), None, index)));
        }
        let can_delete = app.active_layer.is_some() && doc.layers().len() > 1;
        if ui
            .add_enabled(can_delete, egui::Button::image(icons::image(ui, icons::TRASH, 16.0)))
            .on_hover_text("Удалить слой")
            .clicked()
            && let Some(id) = app.active_layer
        {
            commands.push(Box::new(RemoveNode::new(id)));
        }
        let position = app.active_layer.and_then(|a| doc.layers().iter().position(|&l| l == a));
        let count = doc.layers().len();
        if ui
            .add_enabled(
                position.is_some_and(|p| p + 1 < count),
                egui::Button::image(icons::image(ui, icons::UP, 16.0)),
            )
            .on_hover_text("Выше")
            .clicked()
            && let (Some(id), Some(p)) = (app.active_layer, position)
        {
            commands.push(Box::new(MoveNode::new(id, p + 1)));
        }
        if ui
            .add_enabled(position.is_some_and(|p| p > 0), egui::Button::image(icons::image(ui, icons::DOWN, 16.0)))
            .on_hover_text("Ниже")
            .clicked()
            && let (Some(id), Some(p)) = (app.active_layer, position)
        {
            commands.push(Box::new(MoveNode::new(id, p - 1)));
        }
    });
    ui.add_space(4.0);

    for id in layer_ids {
        let Some(node) = doc.node(id) else { continue };
        let props = node.props();
        let active = app.active_layer == Some(id);
        ui.horizontal(|ui| {
            let visible = props.visible;
            if icons::button(ui, if visible { icons::EYE } else { icons::EYE_OFF }, false, "Видимость").clicked()
            {
                commands.push(set_props(id, &props, |p| p.visible = !visible));
            }
            let locked = props.locked;
            if icons::button(ui, if locked { icons::LOCK } else { icons::LOCK_OPEN }, locked, "Блокировка").clicked()
            {
                commands.push(set_props(id, &props, |p| p.locked = !locked));
            }
            match &mut panel.renaming {
                Some((rid, text)) if *rid == id => {
                    let response = ui.add(egui::TextEdit::singleline(text).desired_width(f32::INFINITY));
                    response.request_focus();
                    if response.lost_focus() {
                        let name = text.trim().to_owned();
                        if !name.is_empty() && name != props.name && !ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                            commands.push(set_props(id, &props, |p| p.name = name));
                        }
                        panel.renaming = None;
                    }
                }
                _ => {
                    let shapes = node.children().len();
                    let label = egui::Button::selectable(active, format!("{}  ", props.name))
                        .right_text(RichText::new(shapes.to_string()).weak())
                        .min_size(egui::vec2(ui.available_width(), 0.0));
                    let response = ui.add(label).on_hover_text("Двойной клик — переименовать");
                    if response.clicked() {
                        app.active_layer = Some(id);
                    }
                    if response.double_clicked() {
                        panel.renaming = Some((id, props.name.clone()));
                    }
                }
            }
        });
    }

    if let Some(id) = app.active_layer
        && let Some(node) = doc.node(id)
    {
        let props = node.props();
        ui.separator();
        egui::Grid::new("layer-props").num_columns(2).show(ui, |ui| {
            ui.label("Прозрачность");
            let mut opacity = panel.opacity_drag.filter(|(d, _)| *d == id).map_or(props.opacity, |(_, v)| v);
            let response = ui.add(egui::Slider::new(&mut opacity, 0.0..=1.0));
            if response.changed() {
                panel.opacity_drag = Some((id, opacity));
            }
            let released = response.drag_stopped() || (response.changed() && !response.dragged());
            if released && let Some((_, value)) = panel.opacity_drag.take() {
                commands.push(set_props(id, &props, |p| p.opacity = value));
            }
            ui.end_row();

            ui.label("Наложение");
            let mut blend = props.blend;
            egui::ComboBox::from_id_salt("blend").selected_text(blend.label()).show_ui(ui, |ui| {
                for mode in BlendMode::ALL {
                    ui.selectable_value(&mut blend, mode, mode.label());
                }
            });
            if blend != props.blend {
                commands.push(set_props(id, &props, |p| p.blend = blend));
            }
            ui.end_row();
        });
    }

    for cmd in commands {
        app.execute(cmd);
    }
}

fn set_props(id: NodeId, current: &NodeProps, edit: impl FnOnce(&mut NodeProps)) -> Box<dyn ud_model::Command> {
    let mut props = current.clone();
    edit(&mut props);
    Box::new(SetNodeProps::new(id, props))
}

pub fn canvas_settings(app: &mut UDrawApp, ui: &mut egui::Ui) {
    let canvas = app.doc.doc.canvas;
    let (mut w, mut h) = app.layers_panel.canvas_edit.unwrap_or((canvas.width, canvas.height));
    egui::Grid::new("canvas-props").num_columns(2).show(ui, |ui| {
        ui.label("Ширина");
        ui.add(egui::DragValue::new(&mut w).range(1..=8192).suffix(" px"));
        ui.end_row();
        ui.label("Высота");
        ui.add(egui::DragValue::new(&mut h).range(1..=8192).suffix(" px"));
        ui.end_row();
    });
    app.layers_panel.canvas_edit = Some((w, h));
    let changed = (w, h) != (canvas.width, canvas.height);
    ui.horizontal(|ui| {
        if ui.add_enabled(changed, egui::Button::new("Применить")).clicked() {
            app.execute(Box::new(SetCanvas::new(Canvas { width: w, height: h, ..canvas })));
            app.canvas.fit_requested = true;
        }
        let mut transparent = canvas.background.is_none();
        if ui.checkbox(&mut transparent, "Прозрачный фон").changed() {
            let background = (!transparent).then_some(Rgba::WHITE);
            app.execute(Box::new(SetCanvas::new(Canvas { background, ..canvas })));
        }
    });
    ui.label(RichText::new("Размер холста = размер PNG каждого слоя при экспорте.").small().weak());
}

pub fn status_bar(app: &mut UDrawApp, ui: &mut egui::Ui) {
    ui.horizontal(|ui| {
        let hint = app.tools.current_ref().map_or("Перетаскивайте холст", |t| t.hint());
        if app.status.text.is_empty() {
            ui.label(RichText::new(hint).weak());
        } else {
            let color = if app.status.is_error { Color32::from_rgb(255, 120, 100) } else { ui.visuals().text_color() };
            ui.label(RichText::new(&app.status.text).color(color)).on_hover_text(hint);
        }
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.label(format!("{:.0}%", app.canvas.view.zoom * 100.0));
            ui.label(egui::RichText::new(app.canvas.backend().label()).weak()).on_hover_text("Чем рисуется холст");
            if let Some(p) = app.canvas.cursor_doc {
                ui.label(format!("{:.0}, {:.0}", p.x, p.y));
            }
            if !app.status.text.is_empty() && ui.small_button("✕").on_hover_text("Скрыть сообщение").clicked()
            {
                app.status.text.clear();
            }
        });
    });
}
