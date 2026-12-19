//! Секция «Кисти» в панели «Свойства», как палитра кистей в Illustrator:
//! список с миниатюрами мазка; клик по кисти применяет её к выделенным фигурам
//! и делает кистью новых обводок. Ниже — параметры выбранной кисти.

use crate::app::UDrawApp;
use crate::i18n::{tf, tr};
use crate::icons;
use crate::theme::{self, Palette};
use crate::widgets;
use eframe::egui::{self, Color32, TextureHandle, TextureOptions, Vec2};
use kurbo::{Affine, BezPath};
use std::collections::HashMap;
use ud_model::command::{AddBrush, RemoveBrush, SetBrush, SetStyle};
use ud_model::{BrushDef, BrushId, BrushKind, Command, Document, Paint, Rgba, StrokeStyle, Style};
use ud_render_cpu::render_to_pixmap;
use ud_scene::push_shape;

/// Миниатюра в строке списка и большое превью, в точках интерфейса.
const THUMB: Vec2 = Vec2::new(96.0, 24.0);
const PREVIEW: Vec2 = Vec2::new(240.0, 72.0);
const THUMB_WIDTH: f64 = 7.0;

/// Что нарисовано в текстуре: при любом отличии текстура пересоздаётся.
#[derive(Clone, Debug, PartialEq)]
struct PreviewKey {
    kind: Option<BrushKind>,
    width: f64,
    color: Color32,
    size: Vec2,
    ppp: f32,
}

/// Кэш миниатюр. `TextureHandle` освобождает текстуру при замене или удалении
/// записи, поэтому перерисовка не копит текстуры.
#[derive(Default)]
pub struct BrushesPanel {
    thumbs: HashMap<Option<BrushId>, (PreviewKey, TextureHandle)>,
    preview: Option<(PreviewKey, TextureHandle)>,
}

impl std::fmt::Debug for BrushesPanel {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("BrushesPanel").field("thumbs", &self.thumbs.len()).finish_non_exhaustive()
    }
}

/// Кисть выделения (если у всех выделенных фигур одна) или кисть новых обводок.
fn current_brush(app: &UDrawApp) -> Option<BrushId> {
    let doc = &app.doc.doc;
    let shapes = app.selected_shapes();
    let mut brushes =
        shapes.iter().filter_map(|&id| doc.shape(id)).map(|(_, s)| s.stroke.as_ref().and_then(|s| s.brush));
    match brushes.next() {
        Some(first) if brushes.all(|b| b == first) => first,
        Some(_) => None,
        None => app.settings.brush.filter(|&id| doc.brush(id).is_some()),
    }
}

pub fn section(app: &mut UDrawApp, ui: &mut egui::Ui) {
    let mut commands: Vec<Box<dyn Command>> = Vec::new();
    let mut added = false;
    let mut new_stamp = false;
    let mut chosen: Option<Option<BrushId>> = None;
    let current = current_brush(app);
    let doc = &app.doc.doc;
    let p = theme::palette(ui.ctx());

    let buttons = |ui: &mut egui::Ui| {
        if let Some(id) = current
            && let Some(def) = doc.brush(id)
        {
            if widgets::icon_button(ui, icons::TRASH, true, tr("Удалить кисть (фигуры с ней получат простую обводку)"))
                .clicked()
            {
                commands.push(Box::new(RemoveBrush::new(id)));
            }
            if widgets::icon_button(ui, icons::COPY, true, tr("Дублировать кисть")).clicked() {
                let copy = BrushDef { name: tf("{} копия", &[&def.name]), kind: def.kind.clone() };
                commands.push(Box::new(AddBrush::new(copy)));
                added = true;
            }
        }
        if widgets::icon_button(ui, icons::TEXTURE, true, tr("Новая текстурная кисть из картинки…")).clicked()
        {
            new_stamp = true;
        }
        if widgets::icon_button(ui, icons::FEATHER, true, tr("Новая каллиграфическая кисть")).clicked()
        {
            let def = BrushDef { name: tr("Перо").to_owned(), kind: BrushKind::default_calligraphic() };
            commands.push(Box::new(AddBrush::new(def)));
            added = true;
        }
        if widgets::icon_button(ui, icons::PLUS, true, tr("Новая профильная кисть")).clicked() {
            let def = BrushDef { name: tr("Профиль").to_owned(), kind: BrushKind::default_profile() };
            commands.push(Box::new(AddBrush::new(def)));
            added = true;
        }
    };

    let width = app.settings.stroke_width;
    let panel = &mut app.brushes_panel;
    let mut edited: Option<(BrushId, BrushDef)> = None;
    widgets::section(ui, "brushes", tr("Кисти"), buttons, |ui| {
        ui.spacing_mut().item_spacing.y = 0.0;
        let entries: Vec<(Option<BrushId>, String, Option<BrushKind>)> =
            std::iter::once((None, tr("Простая обводка").to_owned(), None))
                .chain(doc.brushes().map(|(id, b)| (Some(id), b.name.clone(), Some(b.kind.clone()))))
                .collect();
        for (id, name, kind) in entries {
            let (rect, response) = widgets::list_row(ui);
            let selected = current == id;
            widgets::paint_list_row(
                ui,
                rect,
                response.hovered(),
                selected,
                if selected { p.accent } else { p.separator },
            );
            let thumb = panel.thumb(ui.ctx(), doc, id, kind.as_ref(), p);
            let thumb_rect = egui::Rect::from_min_size(rect.left_center() + Vec2::new(12.0, -THUMB.y / 2.0), THUMB);
            egui::Image::new((thumb.id(), THUMB)).paint_at(ui, thumb_rect);
            ui.painter().text(
                rect.left_center() + Vec2::new(12.0 + THUMB.x + 10.0, 0.0),
                egui::Align2::LEFT_CENTER,
                &name,
                egui::FontId::proportional(theme::TEXT_SIZE),
                p.text,
            );
            let action = if app.selection.is_empty() {
                tr("Кисть новых обводок")
            } else {
                tr("Применить к выделенному")
            };
            let tip = kind.as_ref().map_or_else(|| action.to_owned(), |k| format!("{}. {action}", tr(k.label())));
            if response.on_hover_text(tip).clicked() {
                chosen = Some(id);
            }
        }
        ui.spacing_mut().item_spacing.y = 6.0;
        ui.add_space(8.0);

        if let Some(id) = current
            && let Some(def) = doc.brush(id)
        {
            let mut edit = def.clone();
            egui::Frame::new().fill(p.faint).corner_radius(6).inner_margin(8).show(ui, |ui| {
                brush_editor(ui, doc, &mut edit);
                let texture = panel.big_preview(ui.ctx(), doc, &edit.kind, width, p);
                ui.add(egui::Image::new((texture.id(), PREVIEW)));
            });
            if edit != *def {
                edited = Some((id, edit));
            }
        } else {
            widgets::hint(ui, tr("Выберите кисть, чтобы настроить её. Ширина мазка — «Толщина» обводки."));
        }
    });

    if new_stamp && let Some(image) = app.import_image(crate::images::STAMP_MAX_SIDE) {
        let name = app.doc.doc.image(image).map_or_else(|| tr("Текстура").to_owned(), |a| a.name.clone());
        commands.push(Box::new(AddBrush::new(BrushDef { name, kind: BrushKind::default_stamp(image) })));
        added = true;
    }
    if let Some(brush) = chosen {
        app.settings.brush = brush;
        let template = app.settings.style(&app.doc.doc).stroke.unwrap_or_default();
        commands.extend(apply_brush(app, brush, template));
    }
    if let Some((id, def)) = edited {
        app.execute_ui_edit(vec![Box::new(SetBrush::new(id, def))]);
    }
    if !commands.is_empty() {
        app.execute_all(commands, None);
        if added {
            // Новые ключи больше прежних: последняя кисть — только что добавленная.
            app.settings.brush = app.doc.doc.brushes().map(|(id, _)| id).max();
        }
    }
}

/// Команды, задающие кисть выделенным фигурам; фигура без обводки её получает.
fn apply_brush(app: &UDrawApp, brush: Option<BrushId>, template: StrokeStyle) -> Vec<Box<dyn Command>> {
    let doc = &app.doc.doc;
    app.selected_shapes()
        .into_iter()
        .filter(|&id| doc.is_editable(id))
        .filter_map(|id| {
            let mut style = doc.shape(id)?.1.clone();
            let stroke = style.stroke.get_or_insert_with(|| template.clone());
            if stroke.brush == brush {
                return None;
            }
            stroke.brush = brush;
            Some(Box::new(SetStyle::new(id, style)) as Box<dyn Command>)
        })
        .collect()
}

fn percent(v: &mut f32, max: f32) -> egui::Slider<'_> {
    egui::Slider::new(v, 0.0..=max).custom_formatter(|v, _| format!("{:.0} %", v * 100.0))
}

fn brush_editor(ui: &mut egui::Ui, doc: &Document, def: &mut BrushDef) {
    widgets::prop_row(ui, tr("Имя"), |ui| {
        ui.add(egui::TextEdit::singleline(&mut def.name).desired_width(f32::INFINITY));
    });

    match &mut def.kind {
        BrushKind::Profile { taper_start, taper_end, taper_min } => {
            widgets::prop_row(ui, tr("Сужение в начале"), |ui| ui.add(percent(taper_start, 0.5)));
            widgets::prop_row(ui, tr("Сужение в конце"), |ui| ui.add(percent(taper_end, 0.5)));
            widgets::prop_row(ui, tr("Ширина на концах"), |ui| ui.add(percent(taper_min, 1.0)));
        }
        BrushKind::Calligraphic { angle, roundness } => {
            widgets::prop_row(ui, tr("Угол пера"), |ui| {
                ui.add(egui::Slider::new(angle, -90.0..=90.0).suffix(" °"))
            });
            widgets::prop_row(ui, tr("Округлость"), |ui| {
                ui.add(egui::Slider::new(roundness, 0.05..=1.0).custom_formatter(|v, _| format!("{:.0} %", v * 100.0)))
            });
        }
        BrushKind::Stamp { image, spacing, rotate, tint } => {
            let name = doc.image(*image).map_or("", |a| a.name.as_str());
            widgets::prop_row(ui, tr("Картинка"), |ui| ui.label(name));
            widgets::prop_row(ui, tr("Интервал"), |ui| {
                ui.add(
                    egui::Slider::new(spacing, 0.05..=4.0)
                        .logarithmic(true)
                        .custom_formatter(|v, _| format!("{:.0} %", v * 100.0)),
                )
            });
            widgets::prop_row(ui, tr("По направлению"), |ui| {
                ui.add(uare_ui::controls::Switch::new(rotate, "")).on_hover_text(tr("Поворачивать штамп вдоль пути"))
            });
            widgets::prop_row(ui, tr("Цвет обводки"), |ui| {
                ui.add(uare_ui::controls::Switch::new(tint, ""))
                    .on_hover_text(tr("Красить картинку цветом обводки, её альфа служит маской"))
            });
        }
    }
}

/// S-образный мазок, вписанный в `size`.
fn sample_stroke(size: Vec2) -> BezPath {
    let (w, h) = (f64::from(size.x), f64::from(size.y));
    let mut path = BezPath::new();
    path.move_to((w * 0.06, h * 0.68));
    path.curve_to((w * 0.3, h * -0.1), (w * 0.5, h * 1.1), (w * 0.72, h * 0.4));
    path.quad_to((w * 0.84, h * 0.12), (w * 0.94, h * 0.32));
    path
}

impl BrushesPanel {
    fn thumb(
        &mut self,
        ctx: &egui::Context,
        doc: &Document,
        id: Option<BrushId>,
        kind: Option<&BrushKind>,
        p: &Palette,
    ) -> &TextureHandle {
        // Миниатюра показывает форму кисти, поэтому ширина постоянная.
        let key = PreviewKey {
            kind: kind.cloned(),
            width: THUMB_WIDTH,
            color: p.text,
            size: THUMB,
            ppp: ctx.pixels_per_point(),
        };
        let entry = self.thumbs.entry(id);
        let slot = entry.or_insert_with(|| (key.clone(), render(ctx, doc, &key)));
        if slot.0 != key {
            *slot = (key.clone(), render(ctx, doc, &key));
        }
        &slot.1
    }

    fn big_preview(
        &mut self,
        ctx: &egui::Context,
        doc: &Document,
        kind: &BrushKind,
        width: f64,
        p: &Palette,
    ) -> &TextureHandle {
        let key = PreviewKey {
            kind: Some(kind.clone()),
            width: width.min(f64::from(PREVIEW.y) * 0.4),
            color: p.text,
            size: PREVIEW,
            ppp: ctx.pixels_per_point(),
        };
        if self.preview.as_ref().is_none_or(|(k, _)| *k != key) {
            self.preview = Some((key.clone(), render(ctx, doc, &key)));
        }
        &self.preview.as_ref().expect("только что заполнено").1
    }
}

/// Рисует мазок на прозрачном фоне цветом текста темы (картинки кистей — из документа).
fn render(ctx: &egui::Context, doc: &Document, key: &PreviewKey) -> TextureHandle {
    let [r, g, b, a] = key.color.to_normalized_gamma_f32();
    let style = Style {
        fill: None,
        stroke: Some(StrokeStyle {
            paint: Paint::Solid(Rgba::new(r, g, b, a)),
            width: key.width,
            ..StrokeStyle::default()
        }),
        ..Style::default()
    };
    let mut ops = Vec::new();
    push_shape(&sample_stroke(key.size), &style, key.kind.as_ref(), 1.0, doc, &mut ops);
    // Размеры превью — сотни пикселей, приведение безопасно.
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let size = [(key.size.x * key.ppp).round() as u32, (key.size.y * key.ppp).round() as u32];
    let image = render_to_pixmap(&ops, size[0], size[1], Affine::scale(f64::from(key.ppp))).map_or_else(
        || egui::ColorImage::new([1, 1], vec![Color32::TRANSPARENT]),
        |pixmap| egui::ColorImage::from_rgba_premultiplied([size[0] as usize, size[1] as usize], pixmap.data()),
    );
    ctx.load_texture("brush-preview", image, TextureOptions::LINEAR)
}
