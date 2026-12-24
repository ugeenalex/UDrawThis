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
use ud_model::command::{AddBrush, RemoveBrush, SetBrush, SetBrushFolders, SetStyle};
use ud_model::{
    BrushDef, BrushFolder, BrushId, BrushKind, Command, Document, ImageAsset, Paint, Rgba, StrokeStyle, Style,
    TextureFlow,
};
use ud_render_cpu::render_to_pixmap;
use ud_scene::push_shape;

/// Миниатюра в строке списка и большое превью, в точках интерфейса.
const THUMB: Vec2 = Vec2::new(96.0, 24.0);
const PREVIEW: Vec2 = Vec2::new(240.0, 72.0);
const THUMB_WIDTH: f64 = 7.0;
/// Отступ кистей внутри папки.
const FOLDER_INDENT: f32 = 16.0;
const MENU_WIDTH: f32 = 200.0;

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
    /// Отмеченные щелчками кисти: их вместе раскладывают по папкам и удаляют.
    picked: Vec<BrushId>,
    /// Опора диапазона для Shift+щелчка.
    anchor: Option<BrushId>,
    dragging: bool,
    renaming: Option<Rename>,
}

/// Правка имени папки прямо в списке.
#[derive(Debug)]
struct Rename {
    folder: usize,
    text: String,
    /// Поле получило фокус: дальше оно живёт, пока его не покинут.
    focused: bool,
}

/// Строка списка.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Row {
    Basic,
    Folder(usize),
    Brush(BrushId, Option<usize>),
}

/// Строки по порядку: простая обводка, папки с содержимым раскрытых, кисти вне папок.
fn rows(doc: &Document) -> Vec<Row> {
    let mut out = vec![Row::Basic];
    for (i, folder) in doc.brush_folders().iter().enumerate() {
        out.push(Row::Folder(i));
        if folder.open {
            out.extend(folder.brushes.iter().filter(|&&b| doc.brush(b).is_some()).map(|&b| Row::Brush(b, Some(i))));
        }
    }
    let loose = doc.brushes().map(|(id, _)| id).filter(|&id| doc.folder_of_brush(id).is_none());
    out.extend(loose.map(|id| Row::Brush(id, None)));
    out
}

/// Папки, где кисти `ids` переложены в папку `to` (`None` — вынуты из папок).
fn moved(folders: &[BrushFolder], ids: &[BrushId], to: Option<usize>) -> Vec<BrushFolder> {
    let mut out = folders.to_vec();
    for (i, folder) in out.iter_mut().enumerate() {
        if Some(i) == to {
            // уже лежащие здесь остаются на своих местах
            let new: Vec<BrushId> = ids.iter().copied().filter(|b| !folder.brushes.contains(b)).collect();
            folder.brushes.extend(new);
        } else {
            folder.brushes.retain(|b| !ids.contains(b));
        }
    }
    out
}

/// Папки с новой, в которой лежат `ids`. Одноимённых не бывает: имя получает номер.
fn with_new_folder(folders: &[BrushFolder], name: &str, ids: &[BrushId]) -> Vec<BrushFolder> {
    let taken = |n: &str| folders.iter().any(|f| f.name == n);
    let name = std::iter::once(name.to_owned())
        .chain((2..).map(|i: usize| format!("{name} {i}")))
        .find(|n| !taken(n))
        .unwrap_or_default();
    let mut out = moved(folders, ids, None);
    out.push(BrushFolder { name, open: true, brushes: ids.to_vec() });
    out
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
#[derive(Clone, Debug, PartialEq, Eq)]
enum Action {
    Choose(Option<BrushId>),
    Duplicate(Vec<BrushId>),
    Delete(Vec<BrushId>),
    New(NewBrush),
    Toggle(usize),
    /// Переложить кисти в папку или вынуть из папок.
    Move(Vec<BrushId>, Option<usize>),
    /// Новая папка с этими кистями; её имя сразу правится.
    NewFolder(Vec<BrushId>),
    RenameFolder(usize, String),
    /// Папка исчезает, кисти остаются.
    Ungroup(usize),
    /// Папка вместе с кистями.
    DeleteFolder(usize),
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
                "Щелчок по кисти применяет её к выделенному и к новым обводкам. Правая кнопка — дублировать, удалить или убрать в папку; в папку кисть можно и перетащить. Ctrl+щелчок и Shift+щелчок отмечают несколько кистей. Ширина мазка — «Толщина» обводки. Текстура: «Мазок» гнётся вдоль пути, концы картинки остаются на его концах; «Узор» повторяет картинку целиком; «Растянуть» — одна картинка на весь путь; «Штампы» — прямые оттиски с интервалом. «Цвет» — красить картинку цветом обводки: её прозрачность служит маской.",
            ),
        );
    };
    widgets::section(ui, "brushes", tr("Кисти"), help, |ui| {
        ui.spacing_mut().item_spacing.y = 0.0;
        panel.picked.retain(|&id| doc.brush(id).is_some());
        let rows = rows(doc);
        let mut target = None;
        for &row in &rows {
            let rect = match row {
                Row::Folder(i) => folder_row(ui, panel, doc, i, &mut action),
                Row::Basic => brush_row(ui, panel, doc, None, (current.is_none(), has_selection), &rows, &mut action),
                Row::Brush(id, folder) => {
                    let selected = current == Some(id) || (panel.picked.len() > 1 && panel.picked.contains(&id));
                    let state = (selected, has_selection);
                    brush_row(ui, panel, doc, Some((id, folder)), state, &rows, &mut action)
                }
            };
            if panel.dragging && ui.rect_contains_pointer(rect) {
                let to = match row {
                    Row::Folder(i) => Some(i),
                    Row::Brush(_, folder) => folder,
                    Row::Basic => None,
                };
                target = Some(to);
                let stroke = egui::Stroke::new(2.0, p.accent);
                ui.painter().rect_stroke(rect.shrink(1.0), uare_ui::theme::RADIUS, stroke, egui::StrokeKind::Inside);
            }
        }
        if panel.dragging {
            ui.ctx().set_cursor_icon(egui::CursorIcon::Grabbing);
            if ui.input(|i| i.pointer.any_released()) {
                panel.dragging = false;
                if let Some(to) = target {
                    action = Some(Action::Move(panel.picked.clone(), to));
                }
            }
        }
        ui.spacing_mut().item_spacing.y = 6.0;
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            let folder_w = theme::ICON_BUTTON + ui.spacing().item_spacing.x;
            if let Some(new) = new_button(ui, ui.available_width() - folder_w, has_selection) {
                action = Some(Action::New(new));
            }
            let several = if panel.picked.len() > 1 { panel.picked.clone() } else { Vec::new() };
            if widgets::icon_button(ui, icons::FOLDER_PLUS, true, tr("Новая папка (отмеченные кисти лягут в неё)"))
                .clicked()
            {
                action = Some(Action::NewFolder(several));
            }
        });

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
        Some(Action::Delete(ids)) => app.execute_all(removals(&ids), None),
        Some(Action::Duplicate(ids)) => {
            let doc = &app.doc.doc;
            let folder = ids.first().and_then(|&id| doc.folder_of_brush(id));
            let copies = ids.iter().filter_map(|&id| doc.brush(id));
            let copies =
                copies.map(|b| BrushDef { name: tf("{} копия", &[&b.name]), kind: b.kind.clone() }).collect::<Vec<_>>();
            add_brushes(app, copies, folder.map(Place::Folder));
        }
        Some(Action::New(new)) => {
            // новая кисть ложится рядом с текущей
            let folder = current.and_then(|id| app.doc.doc.folder_of_brush(id)).map(Place::Folder);
            let (defs, dir) = new_brushes(app, new);
            // рисунок, из которого сделана кисть, ею не обводится: выделение снимается,
            // и в списке видна новая кисть, а не обводка рисунка
            if new == NewBrush::Selection && !defs.is_empty() {
                app.select(Vec::new());
            }
            let place = if defs.len() > 1 { folder.or(Some(Place::New(dir))) } else { folder };
            add_brushes(app, defs, place);
        }
        Some(Action::Toggle(i)) => {
            let open = app.doc.doc.brush_folders().get(i).is_some_and(|f| f.open);
            app.doc.doc.set_brush_folder_open(i, !open);
        }
        Some(Action::Move(ids, to)) => {
            let folders = moved(app.doc.doc.brush_folders(), &ids, to);
            set_folders(app, "кисти по папкам", folders);
        }
        Some(Action::NewFolder(ids)) => {
            let folders = with_new_folder(app.doc.doc.brush_folders(), tr("Папка"), &ids);
            let folder = folders.len() - 1;
            app.brushes_panel.renaming = Some(Rename { folder, text: folders[folder].name.clone(), focused: false });
            set_folders(app, "новая папка кистей", folders);
        }
        Some(Action::RenameFolder(i, name)) => {
            let mut folders = app.doc.doc.brush_folders().to_vec();
            folders[i].name = name;
            set_folders(app, "имя папки кистей", folders);
        }
        Some(Action::Ungroup(i)) => {
            let mut folders = app.doc.doc.brush_folders().to_vec();
            folders.remove(i);
            set_folders(app, "удаление папки кистей", folders);
        }
        Some(Action::DeleteFolder(i)) => {
            let mut folders = app.doc.doc.brush_folders().to_vec();
            let ids: Vec<BrushId> =
                folders.remove(i).brushes.into_iter().filter(|&b| app.doc.doc.brush(b).is_some()).collect();
            let mut commands = removals(&ids);
            commands.push(Box::new(SetBrushFolders::new("удаление папки кистей", folders)));
            app.execute_all(commands, None);
        }
        None => {}
    }
}

fn removals(ids: &[BrushId]) -> Vec<Box<dyn Command>> {
    ids.iter().map(|&id| Box::new(RemoveBrush::new(id)) as Box<dyn Command>).collect()
}

fn set_folders(app: &mut UDrawApp, label: &'static str, folders: Vec<BrushFolder>) {
    if folders != app.doc.doc.brush_folders() {
        app.execute_all(vec![Box::new(SetBrushFolders::new(label, folders))], None);
    }
}

/// Строка папки: щелчок раскрывает, двойной — имя.
fn folder_row(
    ui: &mut egui::Ui,
    panel: &mut BrushesPanel,
    doc: &Document,
    index: usize,
    action: &mut Option<Action>,
) -> egui::Rect {
    let p = theme::palette(ui.ctx());
    let folder = &doc.brush_folders()[index];
    let (rect, response) = widgets::list_row(ui);
    let hovered = ui.rect_contains_pointer(rect);
    widgets::paint_row(ui, rect, hovered, false);
    let icon_at =
        |x: f32, size: f32| egui::Rect::from_center_size(rect.left_center() + Vec2::new(x, 0.0), Vec2::splat(size));
    let chevron = if folder.open { icons::CHEVRON_DOWN } else { icons::CHEVRON_RIGHT };
    egui::Image::new(chevron).tint(p.text_weak).paint_at(ui, icon_at(16.0, 14.0));
    egui::Image::new(icons::FOLDER).tint(p.text).paint_at(ui, icon_at(36.0, 16.0));
    let bin = bin_rect(rect);
    let text = egui::Rect::from_min_max(
        egui::pos2(rect.left() + 52.0, rect.top()),
        egui::pos2(bin.left() - 4.0, rect.bottom()),
    );
    let font = egui::FontId::proportional(theme::TEXT_SIZE);
    match &mut panel.renaming {
        Some(rename) if rename.folder == index => {
            // в своей области и с постоянным ключом: строка не сжимается, фокус не теряется,
            // когда список под полем перестраивается
            let field = text.shrink2(Vec2::new(0.0, 4.0));
            let field_id = ui.scope_id().with("brush-folder-name");
            let edit = ui
                .new_child(egui::UiBuilder::new().max_rect(field))
                .add_sized(field.size(), egui::TextEdit::singleline(&mut rename.text).id(field_id));
            if !rename.focused && edit.has_focus() {
                rename.focused = true;
            } else if !rename.focused {
                edit.request_focus();
                // имя выделено целиком: набранное его заменяет
                let mut state = egui::text_edit::TextEditState::load(ui.ctx(), edit.id).unwrap_or_default();
                let all = [0, rename.text.chars().count()].map(egui::text::CCursor::new);
                state.cursor.set_char_range(Some(egui::text::CCursorRange::two(all[0], all[1])));
                state.store(ui.ctx(), edit.id);
            } else if edit.lost_focus() || !edit.has_focus() {
                let name = rename.text.trim().to_owned();
                if !name.is_empty() && name != folder.name && !ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                    *action = Some(Action::RenameFolder(index, name));
                }
                panel.renaming = None;
            }
            return rect;
        }
        _ => uare_ui::widgets::truncated(ui, &response, text, &folder.name, font.clone(), p.text),
    }
    if hovered {
        let button = ui.interact(bin, response.id.with("delete"), egui::Sense::click());
        widgets::paint_icon_button(ui, bin, icons::TRASH, true, true, &button);
        if button.on_hover_text(tr("Удалить папку вместе с кистями")).clicked() {
            *action = Some(Action::DeleteFolder(index));
        }
    } else {
        let count = folder.brushes.iter().filter(|&&b| doc.brush(b).is_some()).count();
        ui.painter().text(bin.center(), egui::Align2::CENTER_CENTER, count, font, p.text_weak);
    }
    let mut rename = response.double_clicked();
    if response.clicked() {
        *action = Some(Action::Toggle(index));
    }
    response.context_menu(|ui| {
        ui.set_min_width(MENU_WIDTH);
        rename |= crate::edit::item(ui, true, "Переименовать", "");
        if crate::edit::item(ui, true, "Разгруппировать", "") {
            *action = Some(Action::Ungroup(index));
        }
        if crate::edit::item(ui, true, "Удалить", "") {
            *action = Some(Action::DeleteFolder(index));
        }
    });
    if rename {
        panel.renaming = Some(Rename { folder: index, text: folder.name.clone(), focused: false });
    }
    rect
}

/// Корзина в конце строки.
fn bin_rect(row: egui::Rect) -> egui::Rect {
    egui::Rect::from_center_size(row.right_center() - Vec2::new(18.0, 0.0), Vec2::splat(theme::ICON_BUTTON))
}

/// Строка кисти (`None` — простая обводка): мазок, имя и корзина под курсором или у выбранной.
fn brush_row(
    ui: &mut egui::Ui,
    panel: &mut BrushesPanel,
    doc: &Document,
    brush: Option<(BrushId, Option<usize>)>,
    (selected, has_selection): (bool, bool),
    rows: &[Row],
    action: &mut Option<Action>,
) -> egui::Rect {
    let p = theme::palette(ui.ctx());
    let id = brush.map(|(id, _)| id);
    let def = id.and_then(|id| doc.brush(id));
    let (name, kind) = def.map_or((tr("Простая обводка"), None), |b| (b.name.as_str(), Some(&b.kind)));
    let size = Vec2::new(ui.available_width(), theme::LIST_ROW_HEIGHT);
    let (rect, response) = ui.allocate_exact_size(size, egui::Sense::click_and_drag());
    // `hovered` строки гаснет над её же корзиной
    let hovered = ui.rect_contains_pointer(rect);
    widgets::paint_row(ui, rect, hovered, selected);
    let indent = if brush.is_some_and(|(_, folder)| folder.is_some()) { FOLDER_INDENT } else { 0.0 };
    let thumb = panel.thumb(ui.ctx(), doc, id, kind, p);
    let thumb_rect = egui::Rect::from_min_size(rect.left_center() + Vec2::new(12.0 + indent, -THUMB.y / 2.0), THUMB);
    egui::Image::new((thumb.id(), THUMB)).paint_at(ui, thumb_rect);
    let bin = bin_rect(rect);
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
    let mods = ui.input(|i| i.modifiers);
    let Some(id) = id else {
        if response.clicked() {
            panel.picked.clear();
            *action = Some(Action::Choose(None));
        }
        return rect;
    };
    if response.clicked() {
        if mods.shift || mods.command {
            panel.pick(id, mods.shift, rows);
        } else {
            panel.pick_only(id);
            *action = Some(Action::Choose(Some(id)));
        }
    }
    // перетаскивание и меню неотмеченной кисти берут только её
    if (response.drag_started() || response.secondary_clicked()) && !panel.picked.contains(&id) {
        panel.pick_only(id);
    }
    panel.dragging |= response.drag_started();
    let chosen = || if panel.picked.contains(&id) { panel.picked.clone() } else { vec![id] };
    if hovered || selected {
        let button = ui.interact(bin, response.id.with("delete"), egui::Sense::click());
        widgets::paint_icon_button(ui, bin, icons::TRASH, true, true, &button);
        if button.on_hover_text(tr("Удалить кисть (фигуры с ней получат простую обводку)")).clicked()
        {
            *action = Some(Action::Delete(chosen()));
        }
    }
    response.context_menu(|ui| {
        ui.set_min_width(MENU_WIDTH);
        if crate::edit::item(ui, true, "Дублировать", "") {
            *action = Some(Action::Duplicate(chosen()));
        }
        uare_ui::menu::submenu(ui, tr("В папку"), |ui| {
            for (i, folder) in doc.brush_folders().iter().enumerate() {
                if uare_ui::menu::item(ui, &folder.name, "").clicked() {
                    *action = Some(Action::Move(chosen(), Some(i)));
                }
            }
            if !doc.brush_folders().is_empty() {
                ui.separator();
            }
            if crate::edit::item(ui, true, "Новая папка", "") {
                *action = Some(Action::NewFolder(chosen()));
            }
        });
        if crate::edit::item(ui, doc.folder_of_brush(id).is_some(), "Убрать из папки", "") {
            *action = Some(Action::Move(chosen(), None));
        }
        ui.separator();
        if crate::edit::item(ui, true, "Удалить", "") {
            *action = Some(Action::Delete(chosen()));
        }
    });
    rect
}

/// Кнопка «Новая кисть»; вид кисти — в её меню.
fn new_button(ui: &mut egui::Ui, width: f32, has_selection: bool) -> Option<NewBrush> {
    let mut new = None;
    let button = egui::Button::image_and_text(uare_ui::icons::image(icons::PLUS, ui), tr("Новая кисть"));
    let size = Vec2::new(width, theme::FIELD_HEIGHT);
    let response = ui.add_sized(size, button);
    egui::Popup::menu(&response).gap(4.0).show(|ui| {
        ui.set_min_width(MENU_WIDTH);
        if crate::edit::item(ui, true, "Сужение", "") {
            new = Some(NewBrush::Profile);
        }
        if crate::edit::item(ui, true, "Каллиграфия", "") {
            new = Some(NewBrush::Calligraphic);
        }
        ui.separator();
        if crate::edit::item(ui, true, "Из картинок…", "") {
            new = Some(NewBrush::Image);
        }
        if crate::edit::item(ui, has_selection, "Из выделенного", "") {
            new = Some(NewBrush::Selection);
        }
    });
    new
}

/// Новые кисти и каталог, из которого взяты картинки.
fn new_brushes(app: &mut UDrawApp, new: NewBrush) -> (Vec<BrushDef>, String) {
    let (images, dir) = match new {
        NewBrush::Profile => {
            let def = BrushDef { name: tr("Сужение").to_owned(), kind: BrushKind::default_profile() };
            return (vec![def], String::new());
        }
        NewBrush::Calligraphic => {
            let def =
                BrushDef { name: tr("Каллиграфия").to_owned(), kind: BrushKind::default_calligraphic() };
            return (vec![def], String::new());
        }
        NewBrush::Image => app.import_images(crate::images::STAMP_MAX_SIDE),
        NewBrush::Selection => match selection_picture(app) {
            Ok(asset) => (vec![app.doc.doc.add_image(asset)], String::new()),
            Err(err) => {
                app.error(tf("Не удалось сделать кисть: {}", &[&err]));
                return Default::default();
            }
        },
    };
    let doc = &app.doc.doc;
    let brush = |id| {
        let asset = doc.image(id)?;
        Some(BrushDef { name: asset.name.clone(), kind: BrushKind::default_stamp(id, asset.size()) })
    };
    (images.into_iter().filter_map(brush).collect(), dir)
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

/// Куда положить новые кисти.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Place {
    Folder(usize),
    /// Новая папка с этим именем.
    New(String),
}

/// Добавляет кисти, последнюю делает кистью новых обводок и выделенных фигур — одним шагом истории.
fn add_brushes(app: &mut UDrawApp, defs: Vec<BrushDef>, place: Option<Place>) {
    if defs.is_empty() {
        return;
    }
    let group = ud_tools::next_group();
    let last = app.doc.doc.brushes().map(|(id, _)| id).max();
    app.execute_all(defs.into_iter().map(|d| Box::new(AddBrush::new(d)) as Box<dyn Command>).collect(), Some(group));
    // Новые ключи больше прежних.
    let added: Vec<BrushId> = app.doc.doc.brushes().map(|(id, _)| id).filter(|&id| Some(id) > last).collect();
    let folders = app.doc.doc.brush_folders();
    let folders = match place {
        Some(Place::Folder(i)) => Some(moved(folders, &added, Some(i))),
        Some(Place::New(name)) => {
            Some(with_new_folder(folders, if name.is_empty() { tr("Папка") } else { &name }, &added))
        }
        None => None,
    };
    let mut commands: Vec<Box<dyn Command>> = Vec::new();
    if let Some(folders) = folders {
        commands.push(Box::new(SetBrushFolders::new("новая кисть", folders)));
    }
    app.settings.brush = added.last().copied();
    app.brushes_panel.picked = app.settings.brush.into_iter().collect();
    app.brushes_panel.anchor = app.settings.brush;
    let template = app.settings.style(&app.doc.doc).stroke.unwrap_or_default();
    commands.extend(apply_brush(app, app.settings.brush, template));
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
    fn pick_only(&mut self, id: BrushId) {
        self.picked = vec![id];
        self.anchor = Some(id);
    }

    /// Ctrl+щелчок добавляет или снимает отметку, Shift+щелчок отмечает всё от опоры до строки.
    fn pick(&mut self, id: BrushId, range: bool, rows: &[Row]) {
        let order: Vec<BrushId> =
            rows.iter().filter_map(|r| if let Row::Brush(b, _) = r { Some(*b) } else { None }).collect();
        let at = |b: BrushId| order.iter().position(|&o| o == b);
        if range && let (Some(a), Some(b)) = (self.anchor.and_then(at), at(id)) {
            self.picked = order[a.min(b)..=a.max(b)].to_vec();
            return;
        }
        if let Some(i) = self.picked.iter().position(|&b| b == id) {
            self.picked.remove(i);
        } else {
            self.picked.push(id);
        }
        self.anchor = Some(id);
    }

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

#[cfg(test)]
mod tests {
    use super::*;
    use ud_model::History;

    #[test]
    fn folders_hold_brushes_and_survive_undo() {
        let mut doc = Document::default();
        let mut history = History::default();
        let ids: Vec<BrushId> = doc.brushes().map(|(id, _)| id).collect();
        let mut set = |doc: &mut Document, folders| {
            history.execute(doc, Box::new(SetBrushFolders::new("", folders))).unwrap();
        };
        let folders = with_new_folder(doc.brush_folders(), "Папка", &ids[..1]);
        set(&mut doc, folders);
        let folders = with_new_folder(doc.brush_folders(), "Папка", &[]);
        set(&mut doc, folders);
        assert_eq!(doc.brush_folders()[1].name, "Папка 2");
        assert_eq!(
            rows(&doc),
            [Row::Basic, Row::Folder(0), Row::Brush(ids[0], Some(0)), Row::Folder(1), Row::Brush(ids[1], None)]
        );
        // кисть лежит только в одной папке
        let folders = moved(doc.brush_folders(), &ids, Some(1));
        set(&mut doc, folders);
        assert!(doc.brush_folders()[0].brushes.is_empty());
        assert_eq!(doc.brush_folders()[1].brushes, ids);
        doc.set_brush_folder_open(1, false);
        assert_eq!(rows(&doc), [Row::Basic, Row::Folder(0), Row::Folder(1)]);
        // удалённая кисть исчезает из папки, отмена возвращает её туда же
        let mut h = History::default();
        doc.set_brush_folder_open(1, true);
        h.execute(&mut doc, Box::new(RemoveBrush::new(ids[0]))).unwrap();
        assert!(!rows(&doc).contains(&Row::Brush(ids[0], Some(1))));
        h.undo(&mut doc).unwrap();
        assert!(rows(&doc).contains(&Row::Brush(ids[0], Some(1))));
    }
}
