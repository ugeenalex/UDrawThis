//! Секция «Кисти», как палитра кистей в Illustrator: список библиотеки (`library`) с
//! миниатюрами мазка; клик по кисти применяет её к выделенным фигурам и делает кистью новых
//! обводок. Параметры выбранной стоят над списком и при его прокрутке остаются на месте; в
//! конце списка — кисти, которые есть только в рисунке.

use crate::app::UDrawApp;
use crate::i18n::{tf, tr};
use crate::icons;
use crate::library::fresh;
use crate::theme::{self, Palette};
use crate::widgets;
use eframe::egui::{self, Color32, TextureHandle, TextureOptions, Vec2};
use kurbo::{Affine, BezPath};
use std::collections::HashMap;
use ud_export::ImageOptions;
use ud_model::command::{AddBrush, RemoveBrush, SetBrush, SetBrushFolders, SetStyle};
use ud_model::{
    BrushDef, BrushFolder, BrushId, BrushKind, Command, Document, GroupKey, ImageAsset, Paint, Rgba, StrokeStyle,
    Style, TextureFlow,
};
use ud_render_cpu::render_to_pixmap;
use ud_scene::push_shape;

/// Миниатюра в строке списка и большое превью, в точках интерфейса.
const THUMB: Vec2 = Vec2::new(116.0, 42.0);
const PREVIEW: Vec2 = Vec2::new(288.0, 120.0);
/// Толщина мазка в них: крупная, чтобы была видна текстура, а не только форма.
const THUMB_WIDTH: f64 = 20.0;
const PREVIEW_WIDTH: f64 = 60.0;
/// У кистей без текстуры важна форма: мазок тоньше.
const PLAIN: f64 = 0.45;
const ROW_HEIGHT: f32 = 48.0;
/// Сколько миниатюр рисовать за кадр: большой набор появляется постепенно, не вешая окно.
const THUMBS_PER_FRAME: usize = 6;
/// Отступ кистей внутри папки.
const FOLDER_INDENT: f32 = 16.0;
const MENU_WIDTH: f32 = 200.0;
/// Ниже этого список не сжимается: в низком окне прокручивается вся панель.
const LIST_MIN_HEIGHT: f32 = ROW_HEIGHT * 3.0;
/// Под списком: отступ и строка «Новая кисть».
const FOOTER_HEIGHT: f32 = 8.0 + theme::FIELD_HEIGHT;
/// У краёв списка перетаскиваемая кисть его прокручивает.
const DRAG_EDGE: f32 = 28.0;
const DRAG_SCROLL: f32 = 8.0;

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
    thumbs: HashMap<Current, (PreviewKey, TextureHandle)>,
    /// Сколько миниатюр ещё можно нарисовать в этом кадре.
    budget: usize,
    preview: Option<(PreviewKey, TextureHandle)>,
    /// Отмеченные щелчками кисти: их вместе раскладывают по папкам и удаляют.
    picked: Vec<BrushId>,
    /// Опора диапазона для Shift+щелчка.
    anchor: Option<BrushId>,
    dragging: bool,
    renaming: Option<Rename>,
    /// Новая кисть: список прокрутится к ней.
    reveal: Option<BrushId>,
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

/// Кисть обводки: чья она.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Current {
    Basic,
    /// Ключ в библиотеке.
    Library(BrushId),
    /// Ключ в рисунке: в библиотеке такой нет.
    File(BrushId),
}

/// Строки по порядку: простая обводка, кисти вне папок, папки с содержимым раскрытых. Кисти со
/// звездой — первыми среди соседей.
fn rows(doc: &Document) -> Vec<Row> {
    let push = |out: &mut Vec<Row>, mut ids: Vec<BrushId>, folder: Option<usize>| {
        ids.sort_by_key(|&id| doc.brush(id).is_none_or(|b| !b.starred));
        out.extend(ids.into_iter().map(|id| Row::Brush(id, folder)));
    };
    let mut out = vec![Row::Basic];
    let loose = doc.brushes().map(|(id, _)| id).filter(|&id| doc.folder_of_brush(id).is_none());
    push(&mut out, loose.collect(), None);
    for (i, folder) in doc.brush_folders().iter().enumerate() {
        out.push(Row::Folder(i));
        if folder.open {
            push(&mut out, folder.brushes.iter().copied().filter(|&b| doc.brush(b).is_some()).collect(), Some(i));
        }
    }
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

/// Кисть выделения (`None`, если она у фигур разная) или кисть новых обводок.
fn current_brush(app: &UDrawApp) -> Option<Current> {
    let doc = &app.doc.doc;
    let shapes = app.selected_shapes();
    let mut brushes =
        shapes.iter().filter_map(|&id| doc.shape(id)).map(|(_, s)| s.stroke.as_ref().and_then(|s| s.brush));
    let id = match brushes.next() {
        Some(first) => brushes.all(|b| b == first).then_some(first)?,
        None => app.settings.brush,
    };
    let found = id.and_then(|id| Some((id, doc.brush(id)?)));
    Some(found.map_or(Current::Basic, |(id, b)| app.library.by_uid(b.uid).map_or(Current::File(id), Current::Library)))
}

/// Что создать кнопкой «Новая кисть».
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum NewBrush {
    Profile,
    Calligraphic,
    /// Текстурные из файлов.
    Image,
    /// Наборы Photoshop.
    Abr,
    /// Текстурная из выделенного рисунка.
    Selection,
}

/// Что выбрали в списке кистей.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Action {
    Choose(Current),
    /// Кисти рисунка — в библиотеку; папки — вместе с ними.
    Keep(Vec<BrushId>),
    Duplicate(Vec<BrushId>),
    Delete(Vec<BrushId>),
    Star(Vec<BrushId>, bool),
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
    let in_file = if app.library.is_loading() { Vec::new() } else { app.file_brushes() };
    let doc = app.library.doc();
    let drawing = &app.doc.doc;
    let p = theme::palette(ui.ctx());
    let has_selection = !app.selection.is_empty();
    let panel = &mut app.brushes_panel;
    panel.budget = THUMBS_PER_FRAME;
    let mut edited: Option<(BrushId, BrushDef)> = None;
    let help = |ui: &mut egui::Ui| {
        uare_ui::controls::help(
            ui,
            tr(
                "Список общий для всех файлов. Щелчок по кисти применяет её к выделенному и к новым обводкам. Правая кнопка — дублировать, удалить или убрать в папку; в папку кисть можно и перетащить. Звезда поднимает кисть выше остальных в списке или в своей папке. Ctrl+щелчок и Shift+щелчок отмечают несколько кистей. Ширина мазка — «Толщина» обводки. Текстура: «Мазок» гнётся вдоль пути, концы картинки остаются на его концах; «Узор» повторяет картинку целиком; «Растянуть» — одна картинка на весь путь; «Штампы» — прямые оттиски с интервалом. «Цвет» — красить картинку цветом обводки: её прозрачность служит маской. Из наборов Photoshop берутся отпечатки, интервал и папки; разброс, дрожание и двойные кисти не переносятся.",
            ),
        );
    };
    widgets::section(ui, "brushes", tr("Кисти"), help, |ui| {
        panel.picked.retain(|&id| doc.brush(id).is_some());
        let shown = match current {
            Some(Current::Library(id)) => doc.brush(id).map(|def| (doc, def)),
            Some(Current::File(id)) => drawing.brush(id).map(|def| (drawing, def)),
            Some(Current::Basic) | None => None,
        };
        if let Some((source, def)) = shown {
            let mut edit = def.clone();
            egui::Frame::new().fill(p.faint).corner_radius(6).inner_margin(8).show(ui, |ui| {
                // поля — по ширине рамки, а не панели
                ui.set_width(ui.available_width());
                uare_ui::widgets::fit_fields(ui);
                let texture = panel.big_preview(ui.ctx(), source, &edit.kind, p);
                ui.vertical_centered(|ui| ui.add(egui::Image::new((texture.id(), PREVIEW))));
                // кисть рисунка правят после переноса в библиотеку
                ui.add_enabled_ui(matches!(current, Some(Current::Library(_))), |ui| {
                    brush_editor(ui, source, &mut edit)
                });
            });
            if let Some(Current::Library(id)) = current
                && edit != *def
            {
                edited = Some((id, edit));
            }
            ui.add_space(8.0);
        }

        ui.spacing_mut().item_spacing.y = 0.0;
        let height = (uare_ui::float::popover_height_left(ui) - FOOTER_HEIGHT).max(LIST_MIN_HEIGHT);
        egui::ScrollArea::vertical().id_salt("brush-list").max_height(height).auto_shrink([false, true]).show(
            ui,
            |ui| {
                ui.spacing_mut().item_spacing.y = 0.0;
                list(ui, panel, doc, (current, has_selection), &mut action);
                if !in_file.is_empty() {
                    file_rows(ui, panel, drawing, &in_file, (current, has_selection), &mut action);
                }
            },
        );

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
    });

    if let Some((id, def)) = edited {
        app.edit_library_live(Box::new(SetBrush::new(id, def)));
    }
    match action {
        Some(Action::Choose(brush)) => choose(app, brush),
        Some(Action::Keep(ids)) => keep(app, &ids),
        Some(Action::Delete(ids)) => app.edit_library(removals(&ids), None),
        Some(Action::Star(ids, starred)) => {
            let doc = app.library.doc();
            let star = |&id: &BrushId| {
                let def = BrushDef { starred, ..doc.brush(id)?.clone() };
                Some(Box::new(SetBrush::new(id, def)) as Box<dyn Command>)
            };
            let commands = ids.iter().filter_map(star).collect();
            app.edit_library(commands, None);
        }
        Some(Action::Duplicate(ids)) => {
            let doc = app.library.doc();
            let folder = ids.first().and_then(|&id| doc.folder_of_brush(id));
            let copies = ids.iter().filter_map(|&id| doc.brush(id));
            let copies = copies.map(|b| BrushDef::new(tf("{} копия", &[&b.name]), b.kind.clone())).collect();
            add_brushes(app, copies, folder.map(Place::Folder));
        }
        Some(Action::New(NewBrush::Abr)) => {
            let dialog = rfd::FileDialog::new().add_filter(tr("Кисти Photoshop"), &["abr"]);
            app.jobs.ask("Открываю…", dialog, rfd::FileDialog::pick_files, |paths| {
                Box::new(move |app, _| app.import_abr(paths))
            });
        }
        Some(Action::New(new)) => {
            // новая кисть ложится рядом с текущей
            let folder = match current {
                Some(Current::Library(id)) => app.library.doc().folder_of_brush(id).map(Place::Folder),
                _ => None,
            };
            if new == NewBrush::Image {
                app.pick_pictures(crate::images::STAMP_MAX_SIDE, move |app, assets, dir| {
                    let defs = stamp_brushes(app, assets);
                    let place = if defs.len() > 1 { folder.or(Some(Place::New(dir))) } else { folder };
                    add_brushes(app, defs, place);
                });
                return;
            }
            let defs = new_brushes(app, new);
            // рисунок, из которого сделана кисть, ею не обводится: выделение снимается,
            // и в списке видна новая кисть, а не обводка рисунка
            if new == NewBrush::Selection && !defs.is_empty() {
                app.select(Vec::new());
            }
            add_brushes(app, defs, folder);
        }
        Some(Action::Toggle(i)) => {
            let open = app.library.doc().brush_folders().get(i).is_some_and(|f| f.open);
            app.library.set_folder_open(i, !open);
        }
        Some(Action::Move(ids, to)) => {
            let folders = moved(app.library.doc().brush_folders(), &ids, to);
            set_folders(app, "кисти по папкам", folders);
        }
        Some(Action::NewFolder(ids)) => {
            let folders = with_new_folder(app.library.doc().brush_folders(), tr("Папка"), &ids);
            let folder = folders.len() - 1;
            app.brushes_panel.renaming = Some(Rename { folder, text: folders[folder].name.clone(), focused: false });
            set_folders(app, "новая папка кистей", folders);
        }
        Some(Action::RenameFolder(i, name)) => {
            let mut folders = app.library.doc().brush_folders().to_vec();
            folders[i].name = name;
            set_folders(app, "имя папки кистей", folders);
        }
        Some(Action::Ungroup(i)) => {
            let mut folders = app.library.doc().brush_folders().to_vec();
            folders.remove(i);
            set_folders(app, "удаление папки кистей", folders);
        }
        Some(Action::DeleteFolder(i)) => {
            let doc = app.library.doc();
            let mut folders = doc.brush_folders().to_vec();
            let ids: Vec<BrushId> = folders.remove(i).brushes.into_iter().filter(|&b| doc.brush(b).is_some()).collect();
            let mut commands = removals(&ids);
            commands.push(Box::new(SetBrushFolders::new("удаление папки кистей", folders)));
            app.edit_library(commands, None);
        }
        None => {}
    }
}

/// Кисти и папки библиотеки; кисть перетаскивают в папку и из неё.
fn list(
    ui: &mut egui::Ui,
    panel: &mut BrushesPanel,
    doc: &Document,
    (current, has_selection): (Option<Current>, bool),
    action: &mut Option<Action>,
) {
    let p = theme::palette(ui.ctx());
    let rows = rows(doc);
    let mut target = None;
    for &row in &rows {
        let rect = match row {
            Row::Folder(i) => folder_row(ui, panel, doc, i, action),
            Row::Basic => {
                let state = (current == Some(Current::Basic), has_selection);
                brush_row(ui, panel, doc, None, state, &rows, action)
            }
            Row::Brush(id, folder) => {
                let selected =
                    current == Some(Current::Library(id)) || (panel.picked.len() > 1 && panel.picked.contains(&id));
                let rect = brush_row(ui, panel, doc, Some((id, folder)), (selected, has_selection), &rows, action);
                if panel.reveal == Some(id) {
                    panel.reveal = None;
                    ui.scroll_to_rect(rect, None);
                }
                rect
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
    if !panel.dragging {
        return;
    }
    ui.ctx().set_cursor_icon(egui::CursorIcon::Grabbing);
    if ui.input(|i| i.pointer.any_released()) {
        panel.dragging = false;
        if let Some(to) = target {
            *action = Some(Action::Move(panel.picked.clone(), to));
        }
    } else if let Some(at) = ui.input(|i| i.pointer.hover_pos()) {
        let view = ui.clip_rect();
        let step = if at.y < view.top() + DRAG_EDGE {
            DRAG_SCROLL
        } else if at.y > view.bottom() - DRAG_EDGE {
            -DRAG_SCROLL
        } else {
            return;
        };
        ui.scroll_with_delta(Vec2::new(0.0, step));
        ui.ctx().request_repaint();
    }
}

fn removals(ids: &[BrushId]) -> Vec<Box<dyn Command>> {
    ids.iter().map(|&id| Box::new(RemoveBrush::new(id)) as Box<dyn Command>).collect()
}

fn set_folders(app: &mut UDrawApp, label: &'static str, folders: Vec<BrushFolder>) {
    if folders != app.library.doc().brush_folders() {
        app.edit_library(vec![Box::new(SetBrushFolders::new(label, folders))], None);
    }
}

/// Делает кисть кистью новых обводок и выделенных фигур.
fn choose(app: &mut UDrawApp, brush: Current) {
    let id = match brush {
        Current::Basic => None,
        Current::Library(id) => app.brush_in_doc(id),
        Current::File(id) => Some(id),
    };
    app.settings.brush = id;
    app.library.chosen = match brush {
        Current::Library(id) => app.library.doc().brush(id).map(|b| b.uid),
        Current::Basic | Current::File(_) => None,
    };
    let template = app.settings.style(&app.doc.doc).stroke.unwrap_or_default();
    let commands = apply_brush(app, id, template);
    if !commands.is_empty() {
        app.execute_all(commands, None);
    }
}

/// Переносит кисти рисунка в библиотеку, раскладывая их по тем же папкам.
fn keep(app: &mut UDrawApp, ids: &[BrushId]) {
    let folder = |id: BrushId| {
        let doc = &app.doc.doc;
        doc.folder_of_brush(id).map(|i| doc.brush_folders()[i].name.clone())
    };
    let folders: Vec<Option<String>> = ids.iter().map(|&id| folder(id)).collect();
    let defs = ids.iter().zip(folders).filter_map(|(&id, folder)| Some((app.brush_for_library(id)?, folder))).collect();
    insert(app, defs, "кисти в библиотеку", ud_tools::next_group());
    app.brushes_panel.picked.clear();
}

/// Добавляет готовые кисти (с ключами) в библиотеку, каждую — в папку с её именем.
/// Возвращает их ключи в библиотеке.
pub(crate) fn insert(
    app: &mut UDrawApp,
    defs: Vec<(BrushDef, Option<String>)>,
    label: &'static str,
    group: GroupKey,
) -> Vec<BrushId> {
    let last = app.library.doc().brushes().map(|(id, _)| id).max();
    let (defs, names): (Vec<BrushDef>, Vec<Option<String>>) = defs.into_iter().unzip();
    let commands = defs.into_iter().map(|d| Box::new(AddBrush::new(d)) as Box<dyn Command>).collect();
    app.edit_library(commands, Some(group));
    // Новые ключи больше прежних.
    let added: Vec<BrushId> = app.library.doc().brushes().map(|(id, _)| id).filter(|&id| Some(id) > last).collect();
    let mut folders = app.library.doc().brush_folders().to_vec();
    for (id, name) in added.iter().zip(names) {
        let Some(name) = name else { continue };
        folders = match folders.iter().position(|f| f.name == name) {
            Some(i) => moved(&folders, &[*id], Some(i)),
            None => with_new_folder(&folders, &name, &[*id]),
        };
    }
    if folders != app.library.doc().brush_folders() {
        app.edit_library(vec![Box::new(SetBrushFolders::new(label, folders))], Some(group));
    }
    app.library.seal();
    added
}

/// Кисти, которые есть только в этом рисунке: их можно взять в библиотеку.
fn file_rows(
    ui: &mut egui::Ui,
    panel: &mut BrushesPanel,
    drawing: &Document,
    ids: &[BrushId],
    (current, has_selection): (Option<Current>, bool),
    action: &mut Option<Action>,
) {
    let p = theme::palette(ui.ctx());
    ui.add_space(8.0);
    ui.horizontal(|ui| {
        ui.label(egui::RichText::new(tr("В файле")).font(uare_ui::theme::section_title()).color(p.text_weak));
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.add_space(5.0);
            if widgets::icon_button(ui, icons::LIBRARY, true, tr("Добавить все в библиотеку")).clicked()
            {
                *action = Some(Action::Keep(ids.to_vec()));
            }
        });
    });
    ui.spacing_mut().item_spacing.y = 0.0;
    for &id in ids {
        let Some(def) = drawing.brush(id) else { continue };
        let look = Look {
            key: Current::File(id),
            name: &def.name,
            kind: Some(&def.kind),
            indent: 0.0,
            selected: current == Some(Current::File(id)),
            has_selection,
            starred: None,
        };
        let (rect, response) = paint_brush(ui, panel, drawing, look);
        let hovered = ui.rect_contains_pointer(rect);
        if response.clicked() {
            *action = Some(Action::Choose(Current::File(id)));
        }
        if hovered || look.selected {
            let bin = bin_rect(rect);
            let button = ui.interact(bin, response.id.with("keep"), egui::Sense::click());
            widgets::paint_icon_button(ui, bin, icons::LIBRARY, true, true, &button);
            if button.on_hover_text(tr("Добавить в библиотеку")).clicked() {
                *action = Some(Action::Keep(vec![id]));
            }
        }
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
            if !rename.focused {
                // папки стоят в конце списка: новая может быть за его краем
                ui.scroll_to_rect(rect, None);
            }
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

/// Звезда — слева от корзины.
fn star_rect(row: egui::Rect) -> egui::Rect {
    bin_rect(row).translate(Vec2::new(-theme::ICON_BUTTON, 0.0))
}

/// Строка кисти (`None` — простая обводка): мазок, имя, звезда и корзина под курсором или у
/// выбранной; поставленная звезда видна всегда.
fn brush_row(
    ui: &mut egui::Ui,
    panel: &mut BrushesPanel,
    doc: &Document,
    brush: Option<(BrushId, Option<usize>)>,
    (selected, has_selection): (bool, bool),
    rows: &[Row],
    action: &mut Option<Action>,
) -> egui::Rect {
    let id = brush.map(|(id, _)| id);
    let def = id.and_then(|id| doc.brush(id));
    let (name, kind) = def.map_or((tr("Простая обводка"), None), |b| (b.name.as_str(), Some(&b.kind)));
    let look = Look {
        key: id.map_or(Current::Basic, Current::Library),
        name,
        kind,
        indent: if brush.is_some_and(|(_, folder)| folder.is_some()) { FOLDER_INDENT } else { 0.0 },
        selected,
        has_selection,
        starred: def.map(|b| b.starred),
    };
    let (rect, response) = paint_brush(ui, panel, doc, look);
    // `hovered` строки гаснет над её же корзиной
    let hovered = ui.rect_contains_pointer(rect);
    let bin = bin_rect(rect);
    let mods = ui.input(|i| i.modifiers);
    let Some(id) = id else {
        if response.clicked() {
            panel.picked.clear();
            *action = Some(Action::Choose(Current::Basic));
        }
        return rect;
    };
    if response.clicked() {
        if mods.shift || mods.command {
            panel.pick(id, mods.shift, rows);
        } else {
            panel.pick_only(id);
            *action = Some(Action::Choose(Current::Library(id)));
        }
    }
    // перетаскивание и меню неотмеченной кисти берут только её
    if (response.drag_started() || response.secondary_clicked()) && !panel.picked.contains(&id) {
        panel.pick_only(id);
    }
    panel.dragging |= response.drag_started();
    let chosen = || if panel.picked.contains(&id) { panel.picked.clone() } else { vec![id] };
    let starred = def.is_some_and(|b| b.starred);
    if hovered || selected || starred {
        let p = theme::palette(ui.ctx());
        let star = star_rect(rect);
        let button = ui.interact(star, response.id.with("star"), egui::Sense::click());
        let (icon, tint) = if starred { (icons::STAR_FILLED, p.accent) } else { (icons::STAR, p.text) };
        widgets::paint_icon_tinted(ui, star, icon, tint, button.hovered());
        let tip =
            if starred { tr("Убрать звезду") } else { tr("Поднять выше остальных") };
        if button.on_hover_text(tip).clicked() {
            *action = Some(Action::Star(chosen(), !starred));
        }
    }
    if hovered || selected {
        let button = ui.interact(bin, response.id.with("delete"), egui::Sense::click());
        widgets::paint_icon_button(ui, bin, icons::TRASH, true, true, &button);
        if button.on_hover_text(tr("Удалить кисть (фигуры с ней не изменятся)")).clicked()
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

/// Вид строки кисти.
#[derive(Clone, Copy, Debug)]
struct Look<'a> {
    key: Current,
    name: &'a str,
    kind: Option<&'a BrushKind>,
    indent: f32,
    selected: bool,
    has_selection: bool,
    /// `None` — звезды у строки нет: простая обводка и кисти рисунка.
    starred: Option<bool>,
}

/// Фон, мазок и имя кисти; место справа — под кнопку строки.
fn paint_brush(
    ui: &mut egui::Ui,
    panel: &mut BrushesPanel,
    doc: &Document,
    look: Look<'_>,
) -> (egui::Rect, egui::Response) {
    let p = theme::palette(ui.ctx());
    let size = Vec2::new(ui.available_width(), ROW_HEIGHT);
    let (rect, response) = ui.allocate_exact_size(size, egui::Sense::click_and_drag());
    if !ui.is_rect_visible(rect) {
        return (rect, response);
    }
    let hovered = ui.rect_contains_pointer(rect);
    widgets::paint_row(ui, rect, hovered, look.selected);
    // имени — всё место, не занятое кнопками
    let right = match look.starred {
        Some(starred) if starred || hovered || look.selected => star_rect(rect).left(),
        Some(false) => rect.right() - 4.0,
        _ => bin_rect(rect).left(),
    };
    let at = rect.left_center() + Vec2::new(8.0 + look.indent, -THUMB.y / 2.0);
    let thumb_rect = egui::Rect::from_min_size(at, THUMB);
    if let Some(thumb) = panel.thumb(ui.ctx(), doc, look.key, look.kind, p) {
        egui::Image::new((thumb.id(), THUMB)).paint_at(ui, thumb_rect);
    }
    let text = egui::Rect::from_min_max(
        egui::pos2(thumb_rect.right() + 10.0, rect.top()),
        egui::pos2(right - 4.0, rect.bottom()),
    );
    let font = egui::FontId::proportional(theme::TEXT_SIZE);
    uare_ui::widgets::truncated(ui, &response, text, look.name, font, p.text);
    let tip = if look.has_selection {
        tr("Применить к выделенному")
    } else {
        tr("Кисть новых обводок")
    };
    let tip = look.kind.map_or_else(|| tip.to_owned(), |k| format!("{}. {tip}", tr(k.label())));
    (rect, response.on_hover_text(tip))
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
        if crate::edit::item(ui, true, "Из Photoshop (.abr)…", "") {
            new = Some(NewBrush::Abr);
        }
        if crate::edit::item(ui, has_selection, "Из выделенного", "") {
            new = Some(NewBrush::Selection);
        }
    });
    new
}

/// Новая кисть, которой не нужны файлы.
fn new_brushes(app: &mut UDrawApp, new: NewBrush) -> Vec<BrushDef> {
    match new {
        NewBrush::Profile => vec![BrushDef::new(tr("Сужение"), BrushKind::default_profile())],
        NewBrush::Calligraphic => vec![BrushDef::new(tr("Каллиграфия"), BrushKind::default_calligraphic())],
        NewBrush::Selection => match selection_picture(app) {
            Ok(asset) => stamp_brushes(app, vec![asset]),
            Err(err) => {
                app.error(tf("Не удалось сделать кисть: {}", &[&err]));
                Vec::new()
            }
        },
        // картинки и наборы Photoshop сначала выбирают в диалоге
        NewBrush::Image | NewBrush::Abr => Vec::new(),
    }
}

/// Текстурные кисти из картинок; сами картинки ложатся в библиотеку.
fn stamp_brushes(app: &mut UDrawApp, assets: Vec<ImageAsset>) -> Vec<BrushDef> {
    let brush = |asset: ImageAsset| {
        let (name, size) = (asset.name.clone(), asset.size());
        BrushDef::new(name, BrushKind::default_stamp(app.library.add_image(asset), size))
    };
    assets.into_iter().map(brush).collect()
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

/// Добавляет кисти в библиотеку; последнюю делает кистью новых обводок и выделенных фигур.
fn add_brushes(app: &mut UDrawApp, defs: Vec<BrushDef>, place: Option<Place>) {
    let folder = match place {
        Some(Place::Folder(i)) => app.library.doc().brush_folders().get(i).map(|f| f.name.clone()),
        Some(Place::New(name)) => Some(if name.is_empty() { tr("Папка").to_owned() } else { name }),
        None => None,
    };
    let defs = defs.into_iter().map(|d| (fresh(d), folder.clone())).collect();
    let added = insert(app, defs, "новая кисть", ud_tools::next_group());
    if let Some(&last) = added.last() {
        app.brushes_panel.pick_only(last);
        app.brushes_panel.reveal = Some(last);
        choose(app, Current::Library(last));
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

const fn sample_width(kind: Option<&BrushKind>, full: f64) -> f64 {
    if matches!(kind, Some(BrushKind::Stamp { .. })) { full } else { full * PLAIN }
}

/// Короткий мазок с лёгким изгибом толщиной `width`, вписанный в `size`.
fn sample_stroke(size: Vec2, width: f64) -> BezPath {
    let (w, h) = (f64::from(size.x), f64::from(size.y));
    let (left, right) = (width * 0.6, w - width * 0.6);
    // изгиб — насколько хватает высоты
    let bend = (h - width).max(0.0) * 0.4;
    let mut path = BezPath::new();
    path.move_to((left, h * 0.5 + bend));
    path.curve_to((w * 0.35, h * 0.5 - bend * 2.0), (w * 0.65, h * 0.5 + bend * 2.0), (right, h * 0.5 - bend));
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

    /// Миниатюра кисти; `None` — до неё не дошла очередь, появится в следующих кадрах.
    fn thumb(
        &mut self,
        ctx: &egui::Context,
        doc: &Document,
        id: Current,
        kind: Option<&BrushKind>,
        p: &Palette,
    ) -> Option<&TextureHandle> {
        let key = PreviewKey {
            kind: kind.cloned(),
            width: sample_width(kind, THUMB_WIDTH),
            color: p.text,
            size: THUMB,
            ppp: ctx.pixels_per_point(),
        };
        if self.thumbs.get(&id).is_none_or(|(k, _)| *k != key) {
            if self.budget == 0 {
                ctx.request_repaint();
                return self.thumbs.get(&id).map(|(_, t)| t);
            }
            self.budget -= 1;
            let texture = render(ctx, doc, &key);
            self.thumbs.insert(id, (key, texture));
        }
        self.thumbs.get(&id).map(|(_, t)| t)
    }

    /// Рисунок сменился: ключи его кистей теперь значат другое.
    pub fn forget_file(&mut self) {
        self.thumbs.retain(|id, _| !matches!(id, Current::File(_)));
        self.preview = None;
    }

    fn big_preview(&mut self, ctx: &egui::Context, doc: &Document, kind: &BrushKind, p: &Palette) -> &TextureHandle {
        let key = PreviewKey {
            kind: Some(kind.clone()),
            width: sample_width(Some(kind), PREVIEW_WIDTH),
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
    push_shape(&sample_stroke(key.size, key.width), &style, key.kind.as_ref(), 1.0, doc, &mut ops);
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
            [Row::Basic, Row::Brush(ids[1], None), Row::Folder(0), Row::Brush(ids[0], Some(0)), Row::Folder(1)]
        );
        // кисть лежит только в одной папке
        let folders = moved(doc.brush_folders(), &ids, Some(1));
        set(&mut doc, folders);
        assert!(doc.brush_folders()[0].brushes.is_empty());
        assert_eq!(doc.brush_folders()[1].brushes, ids);
        // звезда поднимает кисть внутри её папки
        let starred = BrushDef { starred: true, ..doc.brush(ids[1]).unwrap().clone() };
        doc.sync_brush(ids[1], starred);
        assert_eq!(rows(&doc)[3..], [Row::Brush(ids[1], Some(1)), Row::Brush(ids[0], Some(1))]);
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
