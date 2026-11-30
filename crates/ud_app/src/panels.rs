use egui::{RichText, Ui};
use ud_model::Rgba;

use crate::editor::{Editor, ToolKind};

pub fn tools_ui(ui: &mut Ui, editor: &mut Editor) {
    ui.heading("Инструменты");
    for kind in ToolKind::ALL {
        if ui
            .selectable_label(editor.tool_kind() == kind, kind.label())
            .clicked()
        {
            editor.set_tool(kind);
        }
    }
    ui.separator();

    ui.label(RichText::new("Обводка").strong());
    color_row(ui, "Цвет", &mut editor.style.stroke);
    ui.add(
        egui::Slider::new(&mut editor.style.stroke_width, 0.5..=64.0)
            .logarithmic(true)
            .text("Толщина"),
    );
    ui.add(egui::Slider::new(&mut editor.style.smoothing, 0.25..=8.0).text("Сглаживание"))
        .on_hover_text("Допуск аппроксимации штриха карандаша в пикселях экрана");
    ui.separator();

    ui.label(RichText::new("Заливка").strong());
    color_row(ui, "Цвет", &mut editor.style.fill);
    ui.separator();

    ui.horizontal(|ui| {
        if ui
            .add_enabled(editor.history.can_undo(), egui::Button::new("Отменить"))
            .clicked()
        {
            editor.undo();
        }
        if ui
            .add_enabled(editor.history.can_redo(), egui::Button::new("Повторить"))
            .clicked()
        {
            editor.redo();
        }
    });
    ui.add_space(8.0);
    ui.label(
        RichText::new("Пан: средняя кнопка или пробел + перетаскивание.\nЗум: Ctrl + колесо. Shift — ровные стороны, Alt — от центра.")
            .small()
            .weak(),
    );
}

pub fn layers_ui(ui: &mut Ui, editor: &mut Editor) {
    ui.horizontal(|ui| {
        ui.heading("Слои");
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let can_remove = editor.doc.root_layers.len() > 1;
            if ui
                .add_enabled(can_remove, egui::Button::new("Удалить"))
                .on_hover_text("Удалить слой")
                .clicked()
            {
                editor.remove_active_layer();
            }
            if ui.button("Новый").on_hover_text("Новый слой").clicked() {
                editor.add_layer();
            }
        });
    });
    ui.separator();

    // Верхний слой показываем первым, как в привычных редакторах.
    let layers: Vec<_> = editor.doc.root_layers.iter().rev().copied().collect();
    for id in layers {
        let Some(node) = editor.doc.node(id) else {
            continue;
        };
        let (name, mut visible, count) = (node.name.clone(), node.visible, node.children().len());
        ui.horizontal(|ui| {
            if ui
                .checkbox(&mut visible, "")
                .on_hover_text("Видимость")
                .changed()
            {
                editor.set_visible(id, visible);
            }
            let label = format!("{name}  ·  {count}");
            if ui
                .selectable_label(editor.active_layer() == id, label)
                .clicked()
            {
                editor.set_active_layer(id);
            }
        });
    }
}

fn color_row(ui: &mut Ui, label: &str, color: &mut Rgba) {
    ui.horizontal(|ui| {
        let mut rgba = [color.r, color.g, color.b, color.a];
        if ui.color_edit_button_rgba_unmultiplied(&mut rgba).changed() {
            *color = Rgba::new(rgba[0], rgba[1], rgba[2], rgba[3]);
        }
        ui.label(label);
    });
}
