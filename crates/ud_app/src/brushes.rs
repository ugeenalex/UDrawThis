//! Вкладка «Кисти»: список кистей документа, редактор параметров и превью мазка.
//! Изменения — командами; протяжка ползунка складывается в один шаг отмены.

use crate::app::UDrawApp;
use crate::icons;
use eframe::egui::{self, RichText, TextureHandle, TextureOptions};
use kurbo::{Affine, BezPath};
use ud_model::command::{AddBrush, RemoveBrush, SetBrush};
use ud_model::{BrushDef, BrushKind, Command, GroupKey, Paint, Rgba, Style};
use ud_render_cpu::render_to_pixmap;
use ud_scene::push_shape;

/// Размер превью в точках интерфейса.
const PREVIEW_SIZE: egui::Vec2 = egui::vec2(240.0, 90.0);

#[derive(Clone, Debug, PartialEq)]
struct PreviewKey {
    kind: BrushKind,
    width: f64,
    color: [f32; 4],
    ppp: f32,
}

#[derive(Default)]
pub struct BrushesPanel {
    /// Ключ жеста правки параметров (пока тянут ползунок или печатают имя).
    edit_group: Option<GroupKey>,
    /// Текстура освобождается при замене `TextureHandle` — утечки при перерисовке нет.
    preview: Option<(PreviewKey, TextureHandle)>,
}

impl std::fmt::Debug for BrushesPanel {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("BrushesPanel").field("edit_group", &self.edit_group).finish_non_exhaustive()
    }
}

pub fn panel(app: &mut UDrawApp, ui: &mut egui::Ui) {
    let mut commands: Vec<Box<dyn Command>> = Vec::new();
    let mut grouped: Option<Box<dyn Command>> = None;
    let mut added = false;
    let doc = &app.doc.doc;
    let current = app.settings.brush.filter(|&id| doc.brush(id).is_some());

    ui.horizontal(|ui| {
        let add = |ui: &mut egui::Ui, text: &str| {
            ui.add(egui::Button::image_and_text(icons::image(ui, icons::PLUS, 14.0), text)).clicked()
        };
        if add(ui, "Профиль") {
            commands
                .push(Box::new(AddBrush::new(BrushDef {
                    name: "Профиль".into(), kind: BrushKind::default_profile()
                })));
            added = true;
        }
        if add(ui, "Перо") {
            let def = BrushDef { name: "Перо".into(), kind: BrushKind::default_calligraphic() };
            commands.push(Box::new(AddBrush::new(def)));
            added = true;
        }
        if let Some(id) = current
            && let Some(def) = doc.brush(id)
        {
            if icons::button(ui, icons::COPY, false, "Дублировать").clicked() {
                let copy = BrushDef { name: format!("{} копия", def.name), kind: def.kind.clone() };
                commands.push(Box::new(AddBrush::new(copy)));
                added = true;
            }
            if icons::button(ui, icons::TRASH, false, "Удалить кисть (фигуры с ней получат простую обводку)").clicked()
            {
                commands.push(Box::new(RemoveBrush::new(id)));
            }
        }
    });
    ui.add_space(4.0);

    let mut chosen = current;
    if ui.add(egui::Button::selectable(current.is_none(), "Простая обводка")).clicked() {
        chosen = None;
    }
    for (id, def) in doc.brushes() {
        let label = egui::Button::selectable(current == Some(id), format!("{}  ", def.name))
            .right_text(RichText::new(def.kind.label()).weak().small())
            .min_size(egui::vec2(ui.available_width(), 0.0));
        if ui.add(label).on_hover_text("Рисовать этой кистью и редактировать её").clicked()
        {
            chosen = Some(id);
        }
    }

    if let Some(id) = current
        && let Some(def) = doc.brush(id)
    {
        ui.separator();
        let mut edited = def.clone();
        brush_editor(ui, &mut edited);
        preview(&mut app.brushes_panel, ui, &edited.kind, app.settings.stroke_width, app.settings.stroke_color);
        if edited != *def {
            grouped = Some(Box::new(SetBrush::new(id, edited)));
        }
    } else {
        ui.label(RichText::new("Выберите кисть, чтобы рисовать ей и настроить её.").small().weak());
    }
    ui.label(
        RichText::new("Ширина мазка — «Толщина» во вкладке «Инструмент». Кисть хранится в документе.").small().weak(),
    );

    app.settings.brush = chosen;
    let panel = &mut app.brushes_panel;
    if let Some(cmd) = grouped {
        let group = *panel.edit_group.get_or_insert_with(ud_tools::next_group);
        app.execute_all(vec![cmd], Some(group));
    }
    let editing = ui.input(|i| i.pointer.any_down()) || ui.memory(|m| m.focused().is_some());
    if !editing && app.brushes_panel.edit_group.take().is_some() {
        app.doc.history.seal();
    }
    if !commands.is_empty() {
        app.execute_all(commands, None);
        if added {
            // Новые ключи больше прежних: последняя кисть — только что добавленная.
            app.settings.brush = app.doc.doc.brushes().map(|(id, _)| id).max();
        }
    }
}

fn brush_editor(ui: &mut egui::Ui, def: &mut BrushDef) {
    egui::Grid::new("brush-editor").num_columns(2).spacing([8.0, 6.0]).show(ui, |ui| {
        ui.label("Имя");
        ui.add(egui::TextEdit::singleline(&mut def.name).desired_width(f32::INFINITY));
        ui.end_row();
        match &mut def.kind {
            BrushKind::Profile { taper_start, taper_end, taper_min } => {
                ui.label("Сужение в начале");
                ui.add(egui::Slider::new(taper_start, 0.0..=0.5).custom_formatter(percent));
                ui.end_row();
                ui.label("Сужение в конце");
                ui.add(egui::Slider::new(taper_end, 0.0..=0.5).custom_formatter(percent));
                ui.end_row();
                ui.label("Ширина на концах");
                ui.add(egui::Slider::new(taper_min, 0.0..=1.0).custom_formatter(percent));
                ui.end_row();
            }
            BrushKind::Calligraphic { angle, roundness } => {
                ui.label("Угол пера");
                ui.add(egui::Slider::new(angle, -90.0..=90.0).suffix("°"));
                ui.end_row();
                ui.label("Округлость");
                ui.add(egui::Slider::new(roundness, 0.05..=1.0).custom_formatter(percent));
                ui.end_row();
            }
        }
    });
}

fn percent(v: f64, _: std::ops::RangeInclusive<usize>) -> String {
    format!("{:.0}%", v * 100.0)
}

/// S-образный мазок для превью, в точках интерфейса.
fn sample_stroke() -> BezPath {
    let (w, h) = (f64::from(PREVIEW_SIZE.x), f64::from(PREVIEW_SIZE.y));
    let mut path = BezPath::new();
    path.move_to((w * 0.08, h * 0.7));
    path.curve_to((w * 0.3, h * -0.1), (w * 0.5, h * 1.1), (w * 0.7, h * 0.4));
    path.quad_to((w * 0.82, h * 0.1), (w * 0.92, h * 0.3));
    path
}

fn preview(panel: &mut BrushesPanel, ui: &mut egui::Ui, kind: &BrushKind, width: f64, color: [f32; 4]) {
    let ppp = ui.ctx().pixels_per_point();
    let key = PreviewKey { kind: kind.clone(), width, color, ppp };
    if panel.preview.as_ref().is_none_or(|(k, _)| *k != key) {
        let [r, g, b, a] = color;
        let style = Style {
            fill: None,
            stroke: Some(ud_model::StrokeStyle {
                paint: Paint::Solid(Rgba::new(r, g, b, a)),
                width: width.min(f64::from(PREVIEW_SIZE.y) * 0.4),
                ..ud_model::StrokeStyle::default()
            }),
            ..Style::default()
        };
        let mut ops = Vec::new();
        push_shape(&sample_stroke(), &style, Some(kind), 1.0, &mut ops);
        // Размер превью — десятки-сотни пикселей, приведение безопасно.
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let size = [(PREVIEW_SIZE.x * ppp).round() as u32, (PREVIEW_SIZE.y * ppp).round() as u32];
        let Some(pixmap) = render_to_pixmap(&ops, size[0], size[1], Affine::scale(f64::from(ppp))) else { return };
        let image = egui::ColorImage::from_rgba_premultiplied([size[0] as usize, size[1] as usize], pixmap.data());
        let texture = ui.ctx().load_texture("brush-preview", image, TextureOptions::LINEAR);
        panel.preview = Some((key, texture));
    }
    if let Some((_, texture)) = &panel.preview {
        egui::Frame::canvas(ui.style()).fill(egui::Color32::from_gray(235)).show(ui, |ui| {
            ui.add(egui::Image::new((texture.id(), PREVIEW_SIZE)));
        });
    }
}
