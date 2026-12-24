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
use ud_export::ImageOptions;
use ud_model::command::{AddBrush, RemoveBrush, SetBrush, SetStyle};
use ud_model::{
    BrushDef, BrushId, BrushKind, Command, Document, ImageAsset, Paint, Rgba, StrokeStyle, Style, TextureFlow,
};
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

/// Что создать кнопкой «Новая кисть».
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum NewBrush {
    Profile,
    Calligraphic,
    /// Текстурная из файла.
    Image,
    /// Текстурная из выделенного рисунка.
    Selection,
}

/// Что выбрали в списке кистей.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Action {
    Choose(Option<BrushId>),
    Duplicate(BrushId),
    Delete(BrushId),
    New(NewBrush),
}

pub fn section(app: &mut UDrawApp, ui: &mut egui::Ui) {
    let mut action: Option<Action> = None;
    let current = current_brush(app);
    let doc = &app.doc.doc;
    let p = theme::palette(ui.ctx());
    let width = app.settings.stroke_width;
    let has_selection = !app.selection.is_empty();
    let panel = &mut app.brushes_panel;
    let mut edited: Option<(BrushId, BrushDef)> = None;
    let help = |ui: &mut egui::Ui| {
        uare_ui::controls::help(
            ui,
            tr(
                "Щелчок по кисти применяет её к выделенному и к новым обводкам. Правая кнопка — дублировать или удалить. Ширина мазка — «Толщина» обводки. Текстура: «Мазок» гнётся вдоль пути, концы картинки остаются на его концах; «Узор» повторяет картинку целиком; «Растянуть» — одна картинка на весь путь; «Штампы» — прямые оттиски с интервалом. «Цвет» — красить картинку цветом обводки: её прозрачность служит маской.",
            ),
        );
    };
    widgets::section(ui, "brushes", tr("Кисти"), help, |ui| {
        ui.spacing_mut().item_spacing.y = 0.0;
        let entries: Vec<(Option<BrushId>, &str, Option<&BrushKind>)> =
            std::iter::once((None, tr("Простая обводка"), None))
                .chain(doc.brushes().map(|(id, b)| (Some(id), b.name.as_str(), Some(&b.kind))))
                .collect();
        for (id, name, kind) in entries {
            if let Some(chosen) = brush_row(ui, panel, doc, (id, name, kind), current == id, has_selection) {
                action = Some(chosen);
            }
        }
        ui.spacing_mut().item_spacing.y = 6.0;
        ui.add_space(8.0);
        if let Some(new) = new_button(ui, has_selection) {
            action = Some(Action::New(new));
        }

        if let Some(id) = current
            && let Some(def) = doc.brush(id)
        {
            ui.add_space(8.0);
            let mut edit = def.clone();
            egui::Frame::new().fill(p.faint).corner_radius(6).inner_margin(8).show(ui, |ui| {
                brush_editor(ui, doc, &mut edit);
                let texture = panel.big_preview(ui.ctx(), doc, &edit.kind, width, p);
                ui.vertical_centered(|ui| ui.add(egui::Image::new((texture.id(), PREVIEW))));
            });
            if edit != *def {
                edited = Some((id, edit));
            }
        }
    });

    if let Some((id, def)) = edited {
        app.execute_ui_edit(vec![Box::new(SetBrush::new(id, def))]);
    }
    match action {
        Some(Action::Choose(brush)) => {
            app.settings.brush = brush;
            let template = app.settings.style(&app.doc.doc).stroke.unwrap_or_default();
            let commands = apply_brush(app, brush, template);
            if !commands.is_empty() {
                app.execute_all(commands, None);
            }
        }
        Some(Action::Delete(id)) => app.execute_all(vec![Box::new(RemoveBrush::new(id))], None),
        Some(Action::Duplicate(id)) => {
            if let Some(def) = app.doc.doc.brush(id) {
                let copy = BrushDef { name: tf("{} копия", &[&def.name]), kind: def.kind.clone() };
                add_brush(app, copy);
            }
        }
        Some(Action::New(new)) => {
            if let Some(def) = new_brush(app, new) {
                // рисунок, из которого сделана кисть, ею не обводится: выделение снимается,
                // и в списке видна новая кисть, а не обводка рисунка
                if new == NewBrush::Selection {
                    app.select(Vec::new());
                }
                add_brush(app, def);
            }
        }
        None => {}
    }
}

/// Строка списка: мазок, имя и корзина под курсором или у выбранной.
fn brush_row(
    ui: &mut egui::Ui,
    panel: &mut BrushesPanel,
    doc: &Document,
    (id, name, kind): (Option<BrushId>, &str, Option<&BrushKind>),
    selected: bool,
    has_selection: bool,
) -> Option<Action> {
    let p = theme::palette(ui.ctx());
    let mut action = None;
    let (rect, response) = widgets::list_row(ui);
    // `hovered` строки гаснет над её же корзиной
    let hovered = ui.rect_contains_pointer(rect);
    widgets::paint_row(ui, rect, hovered, selected);
    let thumb = panel.thumb(ui.ctx(), doc, id, kind, p);
    let thumb_rect = egui::Rect::from_min_size(rect.left_center() + Vec2::new(12.0, -THUMB.y / 2.0), THUMB);
    egui::Image::new((thumb.id(), THUMB)).paint_at(ui, thumb_rect);
    let bin = egui::Rect::from_center_size(rect.right_center() - Vec2::new(18.0, 0.0), Vec2::splat(theme::ICON_BUTTON));
    let text = egui::Rect::from_min_max(
        egui::pos2(thumb_rect.right() + 10.0, rect.top()),
        egui::pos2(bin.left() - 4.0, rect.bottom()),
    );
    let font = egui::FontId::proportional(theme::TEXT_SIZE);
    uare_ui::widgets::truncated(ui, &response, text, name, font, p.text);
    let tip = if has_selection {
        tr("Применить к выделенному")
    } else {
        tr("Кисть новых обводок")
    };
    let response = response.on_hover_text(kind.map_or_else(|| tip.to_owned(), |k| format!("{}. {tip}", tr(k.label()))));
    if response.clicked() {
        action = Some(Action::Choose(id));
    }
    let id = id?;
    if hovered || selected {
        let button = ui.interact(bin, response.id.with("delete"), egui::Sense::click());
        widgets::paint_icon_button(ui, bin, icons::TRASH, true, true, &button);
        if button.on_hover_text(tr("Удалить кисть (фигуры с ней получат простую обводку)")).clicked()
        {
            action = Some(Action::Delete(id));
        }
    }
    response.context_menu(|ui| {
        if crate::edit::item(ui, true, "Дублировать", "") {
            action = Some(Action::Duplicate(id));
        }
        if crate::edit::item(ui, true, "Удалить", "") {
            action = Some(Action::Delete(id));
        }
    });
    action
}

/// Кнопка «Новая кисть» во всю ширину; вид кисти — в её меню.
fn new_button(ui: &mut egui::Ui, has_selection: bool) -> Option<NewBrush> {
    let mut new = None;
    let button = egui::Button::image_and_text(uare_ui::icons::image(icons::PLUS, ui), tr("Новая кисть"));
    let size = Vec2::new(ui.available_width(), theme::FIELD_HEIGHT);
    let response = ui.add_sized(size, button);
    egui::Popup::menu(&response).gap(4.0).show(|ui| {
        ui.set_min_width(200.0);
        if crate::edit::item(ui, true, "Сужение", "") {
            new = Some(NewBrush::Profile);
        }
        if crate::edit::item(ui, true, "Каллиграфия", "") {
            new = Some(NewBrush::Calligraphic);
        }
        ui.separator();
        if crate::edit::item(ui, true, "Из картинки…", "") {
            new = Some(NewBrush::Image);
        }
        if crate::edit::item(ui, has_selection, "Из выделенного", "") {
            new = Some(NewBrush::Selection);
        }
    });
    new
}

fn new_brush(app: &mut UDrawApp, new: NewBrush) -> Option<BrushDef> {
    let image = match new {
        NewBrush::Profile => {
            return Some(BrushDef { name: tr("Сужение").to_owned(), kind: BrushKind::default_profile() });
        }
        NewBrush::Calligraphic => {
            return Some(BrushDef {
                name: tr("Каллиграфия").to_owned(), kind: BrushKind::default_calligraphic()
            });
        }
        NewBrush::Image => app.import_image(crate::images::STAMP_MAX_SIDE)?,
        NewBrush::Selection => match selection_picture(app) {
            Ok(asset) => app.doc.doc.add_image(asset),
            Err(err) => {
                app.error(tf("Не удалось сделать кисть: {}", &[&err]));
                return None;
            }
        },
    };
    let asset = app.doc.doc.image(image)?;
    Some(BrushDef { name: asset.name.clone(), kind: BrushKind::default_stamp(image, asset.size()) })
}

/// Выделенный рисунок картинкой: векторы — в размере, которого хватит крупному мазку.
fn selection_picture(app: &UDrawApp) -> Result<ImageAsset, String> {
    let doc = &app.doc.doc;
    let empty = || tr("в выделении нечего рисовать").to_owned();
    let bounds = ud_export::image::nodes_bounds(doc, &app.selection).ok_or_else(empty)?;
    let side = bounds.width().max(bounds.height()).max(1e-3);
    let opts = ImageOptions { scale: f64::from(crate::images::STAMP_MAX_SIDE) / side, ..ImageOptions::default() };
    let image = ud_export::render_nodes(doc, &app.selection, &opts).map_err(|e| e.to_string())?.ok_or_else(empty)?;
    let png = image.pixmap.encode_png().map_err(|e| e.to_string())?;
    let name = app.selection.first().and_then(|&id| doc.node(id)).map_or("", |n| n.name.as_str());
    let name = if name.is_empty() { tr("Текстура") } else { name };
    ud_io::decode_image(name, png, crate::images::STAMP_MAX_SIDE).map_err(|e| e.to_string())
}

/// Добавляет кисть и делает её кистью новых обводок и выделенных фигур, одним шагом истории.
fn add_brush(app: &mut UDrawApp, def: BrushDef) {
    let group = ud_tools::next_group();
    app.execute_all(vec![Box::new(AddBrush::new(def))], Some(group));
    // Новые ключи больше прежних: последняя кисть — только что добавленная.
    app.settings.brush = app.doc.doc.brushes().map(|(id, _)| id).max();
    let template = app.settings.style(&app.doc.doc).stroke.unwrap_or_default();
    let commands = apply_brush(app, app.settings.brush, template);
    if !commands.is_empty() {
        app.execute_all(commands, Some(group));
    }
    app.doc.history.seal();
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

fn percent(v: &mut f32, max: f32) -> uare_ui::number::Slider<'_> {
    uare_ui::number::Slider::new(v, 0.0..=max).percent()
}

fn brush_editor(ui: &mut egui::Ui, doc: &Document, def: &mut BrushDef) {
    widgets::prop_row(ui, tr("Имя"), |ui| {
        uare_ui::widgets::text(ui, &mut def.name, "");
    });

    match &mut def.kind {
        BrushKind::Profile { taper_start, taper_end, taper_min } => {
            widgets::prop_row(ui, tr("Начало"), |ui| ui.add(percent(taper_start, 0.5)));
            widgets::prop_row(ui, tr("Конец"), |ui| ui.add(percent(taper_end, 0.5)));
            widgets::prop_row(ui, tr("Кончики"), |ui| ui.add(percent(taper_min, 1.0)));
        }
        BrushKind::Calligraphic { angle, roundness } => {
            widgets::prop_row(ui, tr("Угол"), |ui| {
                ui.add(uare_ui::number::Slider::new(angle, -90.0..=90.0).suffix(" °"))
            });
            widgets::prop_row(ui, tr("Округлость"), |ui| {
                ui.add(uare_ui::number::Slider::new(roundness, 0.05..=1.0).percent())
            });
        }
        BrushKind::Stamp { image, flow, spacing, rotate, tint } => {
            let name = doc.image(*image).map_or("", |a| a.name.as_str());
            widgets::prop_row(ui, tr("Картинка"), |ui| ui.label(name));
            widgets::prop_row(ui, tr("Цвет"), |ui| ui.add(uare_ui::controls::Switch::new(tint, "")));
            uare_ui::widgets::caption(ui, tr("Укладка"));
            let flows = [
                (TextureFlow::Stroke, tr("Мазок")),
                (TextureFlow::Pattern, tr("Узор")),
                (TextureFlow::Stretch, tr("Растянуть")),
                (TextureFlow::Stamps, tr("Штампы")),
            ];
            uare_ui::controls::segmented_full(ui, flow, &flows);
            if *flow == TextureFlow::Stamps {
                widgets::prop_row(ui, tr("Интервал"), |ui| {
                    ui.add(uare_ui::number::Slider::new(spacing, 0.05..=4.0).logarithmic(true).percent())
                });
                widgets::prop_row(ui, tr("Поворот"), |ui| ui.add(uare_ui::controls::Switch::new(rotate, "")));
            }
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
