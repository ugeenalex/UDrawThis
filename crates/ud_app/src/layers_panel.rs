//! Панель «Слои» по расположению как в Photoshop: сверху режим наложения и
//! непрозрачность активного слоя, список с видимостью, миниатюрой, именем и
//! замком, внизу кнопки «Добавить картинку», «Добавить референс», «Новый слой»,
//! «Новая папка», «Удалить». Слои и папки перетаскиваются: между строками —
//! порядок, на папку — внутрь неё. Ctrl+щелчок добавляет слой к выделению
//! или убирает его, Shift+щелчок выделяет диапазон; удаление, перетаскивание,
//! наложение и непрозрачность действуют на все выделенные слои. Щелчок по
//! пустому месту списка снимает выделение слоёв. Ctrl+G и «Новая папка» кладут
//! выделенные слои в новую папку (без выделения — пустая папка). Выделение
//! связано с холстом: выбор слоёв выделяет их объекты одной общей рамкой,
//! а выделение объектов на холсте отмечает слои, в которых они лежат.
//! Правая кнопка по слою или папке добавляет эффекты; они показываются
//! строками под слоем (см. [`crate::effects_ui`]).

use crate::app::{Focus, UDrawApp};
use crate::effects_ui::{self, EffectAction};
use crate::i18n::tr;
use crate::icons;
use crate::theme::{self, LIST_ROW_HEIGHT};
use crate::widgets::{self, PANEL_MARGIN};
use eframe::egui::{self, Color32, Pos2, Rect, Sense, Stroke, TextureHandle, TextureOptions, Vec2};
use std::collections::{HashMap, HashSet};
use ud_model::command::{AddNode, RemoveNode, ReparentNode, SetMask, SetNodeProps};
use ud_model::kurbo::Affine;
use ud_model::{BlendMode, Command, Document, Node, NodeId, NodeProps};
use ud_render_cpu::render_to_pixmap;
use ud_scene::{SceneOptions, build_layer};

/// Колонка видимости слева от разделителя.
const EYE_COLUMN: f32 = 36.0;
/// Миниатюра слоя.
const THUMB: Vec2 = Vec2::new(36.0, 26.0);
/// Отступ вложенности в папку (§4 гайда).
const INDENT: f32 = 16.0;
/// Место под стрелку «свернуть».
const CHEVRON: f32 = 18.0;
/// Как часто перерисовывать миниатюры, пока документ меняется, секунды.
const THUMB_INTERVAL: f64 = 0.25;
/// Сколько времени кадра можно потратить на миниатюры.
const THUMBS_BUDGET: std::time::Duration = std::time::Duration::from_millis(6);

/// Куда бросить перетаскиваемый слой.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum DropTarget {
    Above(NodeId),
    Below(NodeId),
    Into(NodeId),
}

/// Как щелчок по строке меняет выделение.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ClickMode {
    /// Обычный щелчок: выделен только этот слой.
    Replace,
    /// Ctrl: добавить слой к выделению или убрать из него.
    Toggle,
    /// Shift: диапазон от опорного слоя до этого.
    Range,
}

impl ClickMode {
    fn from_modifiers(m: egui::Modifiers) -> Self {
        if m.shift {
            Self::Range
        } else if m.command {
            Self::Toggle
        } else {
            Self::Replace
        }
    }
}

/// Переключатель строки: глаз или замок. Меняется вне истории, как в Illustrator.
#[derive(Clone, Copy, Debug)]
enum Flag {
    Visible(bool),
    Lock,
    /// Вместе с папками над узлом: иначе слой остался бы заблокированным через них.
    Unlock,
}

/// Строка списка: слой или папка на своей глубине.
struct Row {
    id: NodeId,
    indent: f32,
    folder: bool,
    /// Можно вложить слои: папка, маска или слой, в котором они уже есть.
    holds: bool,
}

/// Переименование слоя прямо в строке списка.
struct Rename {
    id: NodeId,
    text: String,
    /// Фокус уже запрошен: дальше поле живёт, пока его не покинут.
    focused: bool,
}

/// Состояние панели слоёв между кадрами.
#[derive(Default)]
pub struct LayersPanel {
    renaming: Option<Rename>,
    /// Выделенные слои и папки; активный слой всегда среди них.
    pub(crate) selected: Vec<NodeId>,
    /// Опора диапазона для Shift+щелчка.
    anchor: Option<NodeId>,
    /// Выделение на холсте, с которым панель уже согласована.
    seen_selection: Vec<NodeId>,
    /// Активный слой, с которым панель уже согласована: его смена вне панели
    /// (новый слой, выбор на холсте) делает выделенным только его.
    seen_active: Option<NodeId>,
    pub(crate) canvas_edit: Option<(u32, u32)>,
    collapsed: HashSet<NodeId>,
    /// Выбрали на холсте — список прокручивается к выбранному слою.
    reveal: bool,
    dragging: Option<NodeId>,
    thumbs: HashMap<NodeId, (u64, TextureHandle)>,
    thumbs_time: f64,
}

impl std::fmt::Debug for LayersPanel {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LayersPanel").field("dragging", &self.dragging).finish_non_exhaustive()
    }
}

/// Слои и папки сверху вниз, как в списке; содержимое свёрнутых папок пропускается.
fn rows(doc: &Document, collapsed: &HashSet<NodeId>) -> Vec<Row> {
    fn walk(doc: &Document, ids: &[NodeId], indent: f32, collapsed: &HashSet<NodeId>, out: &mut Vec<Row>) {
        for &id in ids.iter().rev() {
            let Some(node) = doc.node(id).filter(|n| n.is_layer()) else { continue };
            let holds = doc.holds_layers(id);
            out.push(Row { id, indent, folder: node.is_folder(), holds });
            if holds && !collapsed.contains(&id) {
                // у слоя миниатюра правее значка папки: вложенные встают под неё
                let step = if node.is_folder() { INDENT } else { INDENT + CHEVRON };
                walk(doc, node.children(), indent + step, collapsed, out);
            }
        }
    }
    let mut out = Vec::new();
    walk(doc, doc.layers(), 0.0, collapsed, &mut out);
    out
}

/// Выделение и активный слой после щелчка по `clicked` (`order` — строки сверху вниз).
fn click_selection(
    order: &[NodeId],
    selected: &[NodeId],
    anchor: Option<NodeId>,
    active: Option<NodeId>,
    clicked: NodeId,
    mode: ClickMode,
) -> (Vec<NodeId>, NodeId) {
    match mode {
        ClickMode::Replace => (vec![clicked], clicked),
        ClickMode::Toggle if selected.contains(&clicked) => {
            let rest: Vec<NodeId> = selected.iter().copied().filter(|&id| id != clicked).collect();
            // Последний выделенный слой не снимается: активный слой нужен всегда.
            let Some(&last) = rest.last() else { return (vec![clicked], clicked) };
            let active = active.filter(|a| rest.contains(a)).unwrap_or(last);
            (rest, active)
        }
        ClickMode::Toggle => {
            let mut next = selected.to_vec();
            next.push(clicked);
            (next, clicked)
        }
        ClickMode::Range => {
            let from = anchor.and_then(|a| order.iter().position(|&id| id == a));
            let to = order.iter().position(|&id| id == clicked);
            match (from, to) {
                (Some(from), Some(to)) => (order[from.min(to)..=from.max(to)].to_vec(), clicked),
                _ => (vec![clicked], clicked),
            }
        }
    }
}

/// Выделенные узлы без тех, что лежат внутри других выделенных папок,
/// в порядке строк сверху вниз.
fn outermost(doc: &Document, order: &[NodeId], selected: &[NodeId]) -> Vec<NodeId> {
    order
        .iter()
        .copied()
        .filter(|&id| selected.contains(&id))
        .filter(|&id| !selected.iter().any(|&other| other != id && doc.is_inside(id, other)))
        .collect()
}

/// Что экспортировать по Ctrl+E: несколько выбранных в «Слоях» слоёв и папок (внешние, по
/// порядку списка), иначе — выделенные объекты.
pub(crate) fn export_nodes(app: &UDrawApp) -> Vec<NodeId> {
    let doc = &app.doc.doc;
    let picked: Vec<NodeId> = app.layers_panel.selected.iter().copied().filter(|&id| doc.node(id).is_some()).collect();
    if picked.len() > 1 { outermost(doc, &all_rows(doc), &picked) } else { app.selection.clone() }
}

/// Слои, в которых лежат фигуры, в порядке фигур без повторов.
fn layers_of_shapes(doc: &Document, shapes: &[NodeId]) -> Vec<NodeId> {
    let mut layers = Vec::new();
    for layer in shapes.iter().filter_map(|&id| doc.layer_of(id)) {
        if !layers.contains(&layer) {
            layers.push(layer);
        }
    }
    layers
}

/// Доступные для правки объекты (фигуры и группы) выделенных слоёв и папок
/// (`order` — все строки сверху вниз).
fn objects_of_layers(doc: &Document, order: &[NodeId], layers: &[NodeId]) -> Vec<NodeId> {
    outermost(doc, order, layers)
        .into_iter()
        .flat_map(|layer| doc.objects_in(layer))
        .filter(|&id| doc.is_editable(id))
        .collect()
}

/// Замок сменился: заблокированное с холста снимается, а фигуры разблокированных
/// выбранных слоёв выделяются снова. Выбор слоёв в панели не меняется.
fn reselect_after_lock(app: &mut UDrawApp, order: &[NodeId]) {
    let doc = &app.doc.doc;
    let panel = &mut app.layers_panel;
    app.selection.retain(|&id| !doc.is_locked(id));
    if app.selection.is_empty() {
        app.selection = objects_of_layers(doc, order, &panel.selected);
        app.merged_selection = true;
    }
    if app.isolation.is_some_and(|id| doc.is_locked(id)) {
        app.isolation = None;
    }
    panel.seen_selection.clone_from(&app.selection);
}

/// Все строки панели сверху вниз, включая содержимое свёрнутых папок.
fn all_rows(doc: &Document) -> Vec<NodeId> {
    rows(doc, &HashSet::new()).into_iter().map(|r| r.id).collect()
}

/// Ctrl+G в панели и кнопка «Новая папка»: выделенные слои и папки переносятся
/// в новую папку на месте верхнего из них; без выделения — пустая папка.
pub fn group_into_folder(app: &mut UDrawApp) {
    let doc = &app.doc.doc;
    let order = all_rows(doc);
    let selected = outermost(doc, &order, &app.layers_panel.selected);
    let name = doc.unique_layer_name(tr("Папка"));
    let key = ud_tools::next_group();
    let (parent, index) = match selected.first() {
        Some(&top) => match doc.position_of(top) {
            Some((parent, index)) => (parent, Some(index + 1)),
            None => return,
        },
        None => insert_place(doc, app.active_layer),
    };
    let before = doc.children_of(parent).to_vec();
    let label = if selected.is_empty() { "новая папка" } else { "папка из слоёв" };
    app.execute_all(vec![Box::new(AddNode::new(label, Node::folder(name), parent, index))], Some(key));
    let doc = &app.doc.doc;
    let Some(&folder) = doc.children_of(parent).iter().find(|id| !before.contains(id)) else { return };
    // `selected` сверху вниз, в папке дети снизу вверх.
    let moves: Vec<Box<dyn Command>> = selected
        .iter()
        .rev()
        .enumerate()
        .map(|(i, &id)| Box::new(ReparentNode::new(label, id, Some(folder), i)) as Box<dyn Command>)
        .collect();
    app.execute_all(moves, Some(key));
    app.doc.history.seal();
    let doc = &app.doc.doc;
    app.active_layer = Some(folder);
    app.isolation = None;
    let panel = &mut app.layers_panel;
    panel.collapsed.remove(&folder);
    panel.selected = vec![folder];
    panel.anchor = Some(folder);
    panel.seen_active = Some(folder);
    app.selection = objects_of_layers(doc, &all_rows(doc), &[folder]);
    app.merged_selection = true;
    panel.seen_selection.clone_from(&app.selection);
}

/// Копии слоёв и папок — каждая над своим оригиналом; выделенными становятся копии.
fn duplicate_layers(app: &mut UDrawApp, layers: &[NodeId]) {
    let key = ud_tools::next_group();
    let mut copies = Vec::new();
    for &id in layers {
        let doc = &app.doc.doc;
        let (Some(mut tree), Some((parent, index))) = (doc.tree(id), doc.position_of(id)) else { continue };
        // «Слой 2» → «Слой 5»: следующий свободный номер, а не «Слой 2 1»
        let base = tree.node.name.trim_end_matches(|c: char| c.is_ascii_digit()).trim_end();
        tree.node.name = doc.unique_layer_name(if base.is_empty() { tr("Слой") } else { base });
        let before = doc.children_of(parent).to_vec();
        app.execute_all(vec![Box::new(AddNode::tree("копия слоя", tree, parent, Some(index + 1)))], Some(key));
        copies.extend(app.doc.doc.children_of(parent).iter().find(|c| !before.contains(c)));
    }
    app.doc.history.seal();
    let Some(&top) = copies.first() else { return };
    let doc = &app.doc.doc;
    app.active_layer = Some(top);
    app.isolation = None;
    app.selection = objects_of_layers(doc, &all_rows(doc), &copies);
    app.merged_selection = true;
    let panel = &mut app.layers_panel;
    panel.anchor = Some(top);
    panel.seen_active = Some(top);
    panel.seen_selection.clone_from(&app.selection);
    panel.selected = copies;
}

/// Последний слой с фигурами не удаляется: рисовать было бы некуда.
fn can_remove(doc: &Document, removed: &[NodeId]) -> bool {
    !removed.is_empty() && doc.drawing_layers().into_iter().any(|l| !removed.iter().any(|&r| doc.is_inside(l, r)))
}

fn remove_commands(layers: &[NodeId]) -> impl Iterator<Item = Box<dyn Command>> {
    layers.iter().map(|&id| Box::new(RemoveNode::new(id)) as Box<dyn Command>)
}

/// Команды переноса нескольких узлов: первый встаёт на место бросания,
/// остальные — под ним в прежнем порядке.
fn move_commands(doc: &Document, moved: &[NodeId], target: DropTarget) -> Vec<Box<dyn Command>> {
    let (DropTarget::Above(row) | DropTarget::Below(row) | DropTarget::Into(row)) = target;
    if moved.iter().any(|&m| doc.is_inside(row, m)) {
        return Vec::new();
    }
    // Места считаются по черновой копии: каждый перенос сдвигает индексы следующих.
    let mut scratch = doc.clone();
    let mut target = target;
    let mut out: Vec<Box<dyn Command>> = Vec::new();
    for &id in moved {
        if let Some((parent, index)) = drop_place(&scratch, id, target) {
            if ReparentNode::new("порядок слоёв", id, parent, index).apply(&mut scratch).is_err() {
                break;
            }
            out.push(Box::new(ReparentNode::new("порядок слоёв", id, parent, index)));
        }
        target = DropTarget::Below(id);
    }
    out
}

/// Куда вставить новый слой или папку: в активную папку или маску наверх, иначе над активным слоем.
fn insert_place(doc: &Document, active: Option<NodeId>) -> (Option<NodeId>, Option<usize>) {
    let Some(active) = active else { return (None, None) };
    if doc.node(active).is_some_and(|n| n.is_folder() || n.is_mask()) {
        return (Some(active), None);
    }
    doc.position_of(active).map_or((None, None), |(parent, index)| (parent, Some(index + 1)))
}

/// Родитель и место для переноса `moved` по цели бросания.
fn drop_place(doc: &Document, moved: NodeId, target: DropTarget) -> Option<(Option<NodeId>, usize)> {
    let (parent, index) = match target {
        DropTarget::Into(folder) => (Some(folder), doc.children_of(Some(folder)).len()),
        DropTarget::Above(row) | DropTarget::Below(row) => {
            let (parent, index) = doc.position_of(row)?;
            (parent, if matches!(target, DropTarget::Above(_)) { index + 1 } else { index })
        }
    };
    if parent.is_some_and(|p| doc.is_inside(p, moved)) {
        return None;
    }
    let (old_parent, old_index) = doc.position_of(moved)?;
    // Индекс считается после того, как узел вынут со старого места.
    let index = if old_parent == parent && old_index < index { index - 1 } else { index };
    (old_parent != parent || old_index != index).then_some((parent, index))
}

fn set_props(id: NodeId, current: &NodeProps, edit: impl FnOnce(&mut NodeProps)) -> Box<dyn Command> {
    let mut props = current.clone();
    edit(&mut props);
    Box::new(SetNodeProps::new(id, props))
}

pub fn layers(app: &mut UDrawApp, ui: &mut egui::Ui) {
    let palette = theme::palette(ui.ctx());
    if ui.ui_contains_pointer() && ui.input(|i| i.pointer.any_pressed()) {
        app.focus = Focus::Layers;
    }
    let mut commands: Vec<Box<dyn Command>> = Vec::new();
    // Куда добавят новый слой или папку и кто там уже был: новый узел станет активным.
    let place = insert_place(&app.doc.doc, app.active_layer).0;
    let siblings_before = app.doc.doc.children_of(place).to_vec();
    sync_with_canvas(app);

    // Кнопки внизу панели; вставка картинки и папка из выделенных слоёв — после панели.
    let (picture, new_folder) = egui::Panel::bottom("layers-buttons")
        .frame(egui::Frame::new())
        .resizable(false)
        .show(ui, |ui| bottom_bar(app, ui, &mut commands))
        .inner;

    let opacity_edit = top_controls(app, ui, &mut commands);
    ui.add_space(4.0);

    let doc = &app.doc.doc;
    let panel = &mut app.layers_panel;
    let rows = rows(doc, &panel.collapsed);
    // Диапазон по Shift — по видимым строкам, перенос и удаление — по всем.
    let visible: Vec<NodeId> = rows.iter().map(|r| r.id).collect();
    let order = all_rows(doc);
    panel.refresh_thumbs(ui.ctx(), doc);
    let mut click = None;
    let mut drop_target = None;
    let mut flags: Vec<(NodeId, Flag)> = Vec::new();
    let mut effect_actions: Vec<EffectAction> = Vec::new();
    let mut export: Option<Vec<NodeId>> = None;
    let mut duplicate: Vec<NodeId> = Vec::new();
    let pointer = ui.input(|i| i.pointer.latest_pos());

    // Пустое место под строками: щелчок снимает выделение слоёв. Это фон под списком,
    // а не строка в нём: место, занятое в прокрутке под «остаток», при дробном масштабе
    // интерфейса округлялось на долю пикселя больше окна и включало полосу прокрутки.
    let background = ui.interact(ui.available_rect_before_wrap(), ui.scope_id().with("layers-empty"), Sense::click());
    egui::ScrollArea::vertical().id_salt("layers-list").auto_shrink([false, false]).show(ui, |ui| {
        ui.spacing_mut().item_spacing.y = 0.0;
        for row in &rows {
            let Some(node) = doc.node(row.id) else { continue };
            let props = node.props();
            let id = row.id;
            let size = Vec2::new(ui.available_width(), LIST_ROW_HEIGHT);
            let (rect, response) = ui.allocate_exact_size(size, Sense::click_and_drag());
            let selected = panel.selected.contains(&id);
            // без цветной полосы слоя; выделение и наведение — скруглённой «таблеткой»
            widgets::paint_row(ui, rect, response.hovered(), selected);
            if selected && panel.reveal {
                response.scroll_to_me(Some(egui::Align::Center));
                panel.reveal = false;
            }
            let painter = ui.painter_at(rect);

            // Видимость — своя колонка с разделителем.
            let eye_rect =
                Rect::from_center_size(rect.left_center() + Vec2::new(EYE_COLUMN / 2.0 + 2.0, 0.0), Vec2::splat(24.0));
            let eye = ui.interact(eye_rect, response.id.with("eye"), Sense::click());
            let eye_icon = if props.visible { icons::EYE } else { icons::EYE_OFF };
            // скрытая папка прячет и слои в ней: их глаз открыт, но приглушён, как и замок
            let shown = doc.is_shown(id);
            widgets::paint_icon_button(ui, eye_rect, eye_icon, true, shown, &eye);
            let eye_hint = if props.visible && !shown {
                tr("Скрыт вместе с папкой")
            } else {
                tr("Видимость")
            };
            if eye.on_hover_text(eye_hint).clicked() {
                flags.push((id, Flag::Visible(!props.visible)));
            }
            if !selected {
                painter.vline(rect.left() + EYE_COLUMN + 4.0, rect.y_range().shrink(6.0), Stroke::new(1.0, palette.bg));
            }

            let mut x = rect.left() + EYE_COLUMN + 10.0 + row.indent;
            if row.holds {
                let open = !panel.collapsed.contains(&id);
                let chevron_rect = Rect::from_center_size(Pos2::new(x + 7.0, rect.center().y), Vec2::splat(18.0));
                let chevron = ui.interact(chevron_rect, response.id.with("open"), Sense::click());
                let icon = if open { icons::CHEVRON_DOWN } else { icons::CHEVRON_RIGHT };
                egui::Image::new(icon).tint(palette.text_weak).paint_at(ui, chevron_rect.shrink(2.0));
                if chevron.clicked() && !panel.collapsed.remove(&id) {
                    panel.collapsed.insert(id);
                }
                x += CHEVRON;
            }
            if row.folder {
                let folder_rect = Rect::from_center_size(Pos2::new(x + 10.0, rect.center().y), Vec2::splat(16.0));
                egui::Image::new(icons::FOLDER).tint(palette.text).paint_at(ui, folder_rect);
                paint_badges(ui, folder_rect.expand(3.0), node);
                x += 26.0;
            } else {
                let thumb_rect = Rect::from_min_size(Pos2::new(x, rect.center().y - THUMB.y / 2.0), THUMB);
                panel.paint_thumb(ui, thumb_rect, doc, id);
                paint_badges(ui, thumb_rect, node);
                x += THUMB.x + 8.0;
            }
            if node.is_reference() {
                let mark = Rect::from_center_size(Pos2::new(x + 8.0, rect.center().y), Vec2::splat(16.0));
                egui::Image::new(icons::REFERENCE).tint(palette.text_weak).paint_at(ui, mark);
                x += 22.0;
            }

            // Замок справа: виден, когда слой заблокирован или строка под курсором.
            let lock_rect = Rect::from_center_size(rect.right_center() - Vec2::new(20.0, 0.0), Vec2::splat(24.0));
            let lock = ui.interact(lock_rect, response.id.with("lock"), Sense::click());
            // замок папки действует и на слои в ней: у них он приглушён
            let locked = doc.is_locked(id);
            if locked || response.hovered() || lock.hovered() {
                let icon = if locked { icons::LOCK } else { icons::LOCK_OPEN };
                widgets::paint_icon_button(ui, lock_rect, icon, true, props.locked, &lock);
            }
            let inherited = locked && !props.locked;
            let lock_hint = if inherited {
                tr("Разблокировать вместе с папкой")
            } else {
                tr("Блокировка")
            };
            if lock.on_hover_text(lock_hint).clicked() {
                flags.push((id, if locked { Flag::Unlock } else { Flag::Lock }));
            }

            let text_rect =
                Rect::from_min_max(Pos2::new(x, rect.top()), Pos2::new(lock_rect.left() - 4.0, rect.bottom()));
            match &mut panel.renaming {
                Some(rename) if rename.id == id => {
                    let edit =
                        ui.put(text_rect.shrink2(Vec2::new(0.0, 4.0)), egui::TextEdit::singleline(&mut rename.text));
                    // Фокус запрашивается один раз. Запрос в каждом кадре не давал полю
                    // отпустить фокус ни по Enter, ни по щелчку мимо, и все остальные
                    // текстовые поля программы переставали принимать ввод.
                    if !rename.focused {
                        edit.request_focus();
                        rename.focused = true;
                    } else if edit.lost_focus() || !edit.has_focus() {
                        let name = rename.text.trim().to_owned();
                        if !name.is_empty() && name != props.name && !ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                            commands.push(set_props(id, &props, |p| p.name = name));
                        }
                        panel.renaming = None;
                    }
                }
                _ => {
                    let font = egui::FontId::proportional(theme::TEXT_SIZE);
                    let color = if props.visible { palette.text } else { palette.text_weak };
                    ui.painter_at(text_rect).text(
                        text_rect.left_center(),
                        egui::Align2::LEFT_CENTER,
                        &props.name,
                        font,
                        color,
                    );
                }
            }

            if response.drag_started() {
                panel.dragging = Some(id);
            }
            if let (Some(moved), Some(p)) = (panel.dragging, pointer)
                && moved != id
                && !panel.selected.contains(&id)
                && rect.contains(p)
            {
                let t = (p.y - rect.top()) / rect.height();
                let target = if row.holds && (0.25..0.75).contains(&t) {
                    DropTarget::Into(id)
                } else if t < 0.5 {
                    DropTarget::Above(id)
                } else {
                    DropTarget::Below(id)
                };
                paint_drop_marker(ui, rect, target, palette.accent);
                drop_target = Some(target);
            }
            let hint = format!(
                "{}\n{}",
                tr("Двойной клик — переименовать, перетаскивание — порядок"),
                tr("Ctrl+щелчок — добавить к выделению, Shift+щелчок — диапазон")
            );
            let response = if node.is_reference() {
                response
                    .on_hover_text(format!("{}\n{hint}", tr("Референс: виден при рисовании, в экспорт не попадает")))
            } else {
                response.on_hover_text(hint)
            };
            if response.clicked() {
                click = Some((id, ui.input(|i| ClickMode::from_modifiers(i.modifiers))));
            } else if response.secondary_clicked() && !panel.selected.contains(&id) {
                // Правая кнопка, как в Photoshop, сначала выбирает слой, к которому меню.
                click = Some((id, ClickMode::Replace));
            } else if response.drag_started() && !panel.selected.contains(&id) {
                // Перетаскивание невыделенного слоя берёт только его.
                click = Some((id, ClickMode::Replace));
            }
            if response.double_clicked() {
                panel.renaming = Some(Rename { id, text: props.name.clone(), focused: false });
            }
            response.context_menu(|ui| {
                // Правая кнопка уже выбрала слой, если он не был среди выделенных.
                let chosen = if panel.selected.contains(&id) { &panel.selected[..] } else { &[id] };
                let chosen = outermost(doc, &order, chosen);
                if crate::edit::item(ui, true, "Переименовать", "") {
                    panel.renaming = Some(Rename { id, text: props.name.clone(), focused: false });
                }
                if crate::edit::item(ui, true, "Дублировать", "") {
                    duplicate.clone_from(&chosen);
                }
                if crate::edit::item(ui, can_remove(doc, &chosen), "Удалить", "") {
                    commands.extend(remove_commands(&chosen));
                }
                ui.separator();
                if crate::edit::item(ui, true, if locked { "Разблокировать" } else { "Заблокировать" }, "")
                {
                    flags.extend(chosen.iter().map(|&l| (l, if locked { Flag::Unlock } else { Flag::Lock })));
                }
                if node.can_mask() {
                    let label = if node.is_mask() { "Обычный слой" } else { "Сделать маской" };
                    if crate::edit::item(ui, true, label, "") {
                        let maskable = chosen.iter().filter(|&&l| doc.node(l).is_some_and(Node::can_mask));
                        commands
                            .extend(maskable.map(|&l| Box::new(SetMask::new(l, !node.is_mask())) as Box<dyn Command>));
                    }
                }
                effects_ui::layer_menu(ui, doc, id, &mut effect_actions);
                ui.separator();
                if crate::edit::item(ui, true, "Экспортировать…", "") {
                    export = Some(chosen);
                }
            });
        }
    });
    let clear = background.clicked();
    // Слой удалили или спрятали в свёрнутую папку — поля больше нет, переименование закончено.
    if panel.renaming.as_ref().is_some_and(|r| !rows.iter().any(|row| row.id == r.id)) {
        panel.renaming = None;
    }

    if let Some((id, mode)) = click {
        let (selected, active) = click_selection(&visible, &panel.selected, panel.anchor, app.active_layer, id, mode);
        if mode != ClickMode::Range {
            panel.anchor = Some(id);
        }
        app.selection = objects_of_layers(doc, &order, &selected);
        app.merged_selection = true;
        app.isolation = None;
        panel.seen_selection.clone_from(&app.selection);
        panel.selected = selected;
        panel.seen_active = Some(active);
        app.active_layer = Some(active);
    } else if clear {
        panel.selected.clear();
        app.selection.clear();
        app.isolation = None;
        panel.seen_selection.clear();
    }
    if panel.dragging.is_some() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::Grabbing);
        if ui.input(|i| i.pointer.any_released()) {
            panel.dragging = None;
            if let Some(target) = drop_target {
                commands.extend(move_commands(doc, &outermost(doc, &order, &panel.selected), target));
            }
        }
    }
    for action in effect_actions {
        commands.extend(effects_ui::command(doc, action));
    }
    let relocked = flags.iter().any(|(_, f)| matches!(f, Flag::Lock | Flag::Unlock));
    for (id, flag) in flags {
        let result = match flag {
            Flag::Visible(v) => app.doc.doc.set_visible(id, v),
            Flag::Lock => app.doc.doc.set_locked(id, true),
            Flag::Unlock => app.doc.doc.unlock(id),
        };
        if let Err(err) = result {
            app.error(err.to_string());
        }
    }
    if relocked {
        reselect_after_lock(app, &order);
        // «Слой заблокирован» в строке состояния больше не к месту
        app.info("");
    }
    app.execute_all(commands, None);
    let doc = &app.doc.doc;
    if let Some(&created) = doc.children_of(place).iter().find(|id| !siblings_before.contains(id)) {
        app.active_layer = Some(created);
    }
    // Непрозрачность перетаскиванием: один шаг истории на весь жест.
    if !opacity_edit.is_empty() {
        app.execute_ui_edit(opacity_edit);
    }
    if let Some(reference) = picture {
        app.add_picture(reference);
    }
    if new_folder {
        group_into_folder(app);
    }
    if !duplicate.is_empty() {
        duplicate_layers(app, &duplicate);
    }
    if let Some(nodes) = export {
        app.open_export(Some(crate::export_dialog::ExportKind::Selection), nodes);
    }
}

/// Значки на миниатюре: в левом нижнем углу — у слоя есть включённые эффекты (один значок,
/// сколько бы их ни было), в правом нижнем — слой работает маской.
fn paint_badges(ui: &egui::Ui, thumb: Rect, node: &ud_model::Node) {
    let p = theme::palette(ui.ctx());
    let badge = |corner: Pos2, icon: egui::ImageSource<'static>| {
        let rect = Rect::from_center_size(corner, Vec2::splat(16.0));
        ui.painter().circle_filled(corner, 8.5, p.panel);
        ui.painter().circle_filled(corner, 7.0, p.accent);
        egui::Image::new(icon).tint(egui::Color32::WHITE).paint_at(ui, rect.shrink(3.5));
    };
    if node.effects().iter().any(|e| e.enabled) {
        badge(thumb.left_bottom() + Vec2::new(3.0, -3.0), icons::EFFECTS);
    }
    if node.is_mask() {
        badge(thumb.right_bottom() + Vec2::new(-3.0, -3.0), uare_ui::icons::MASK);
    }
}

fn paint_drop_marker(ui: &egui::Ui, rect: Rect, target: DropTarget, accent: Color32) {
    let painter = ui.painter();
    match target {
        DropTarget::Above(_) => {
            painter.hline(rect.x_range(), rect.top() + 1.0, Stroke::new(2.0, accent));
        }
        DropTarget::Below(_) => {
            painter.hline(rect.x_range(), rect.bottom() - 1.0, Stroke::new(2.0, accent));
        }
        DropTarget::Into(_) => {
            painter.rect_stroke(rect.shrink(1.0), 2.0, Stroke::new(2.0, accent), egui::StrokeKind::Inside);
        }
    }
}

/// Режим наложения и непрозрачность активного слоя; правка применяется ко всем выделенным.
fn top_controls(app: &UDrawApp, ui: &mut egui::Ui, commands: &mut Vec<Box<dyn Command>>) -> Vec<Box<dyn Command>> {
    let mut opacity_edit = Vec::new();
    let doc = &app.doc.doc;
    let Some(props) = app.active_layer.and_then(|id| doc.node(id)).map(Node::props) else { return opacity_edit };
    // Без выделения слоёв поля относятся к активному слою.
    let selected = &app.layers_panel.selected;
    let ids: Vec<NodeId> = if selected.is_empty() { app.active_layer.into_iter().collect() } else { selected.clone() };
    let targets: Vec<(NodeId, NodeProps)> =
        ids.iter().filter_map(|&id| doc.node(id).map(|n| (id, n.props()))).collect();
    widgets::panel_body(ui, |ui| {
        ui.horizontal(|ui| {
            // колонка поля вместе со слотом «%»: всё вмещается в ширину панели, иначе строка
            // расширяет содержимое и значки справа в списке слоёв уезжают за край
            let field_column = 72.0;
            let combo_width = (ui.available_width() - field_column - ui.spacing().item_spacing.x).max(80.0);
            let mut blend = props.blend;
            egui::ComboBox::from_id_salt("blend") // uare-ui: исключение — режимов наложения много
                .width(combo_width)
                .selected_text(tr(blend.label()))
                .show_ui(ui, |ui| {
                    for mode in BlendMode::ALL {
                        ui.selectable_value(&mut blend, mode, tr(mode.label()));
                    }
                })
                .response
                .on_hover_text(tr("Наложение"));
            if blend != props.blend {
                commands.extend(targets.iter().map(|(id, p)| set_props(*id, p, |p| p.blend = blend)));
            }
            let mut opacity = props.opacity * 100.0;
            let field =
                widgets::value_field(&mut opacity, 0.0..=100.0).suffix(" %").max_decimals(0).column(field_column);
            let response = ui.add(field).on_hover_text(tr("Непрозрачность"));
            if response.changed() {
                opacity_edit =
                    targets.iter().map(|(id, p)| set_props(*id, p, |p| p.opacity = opacity / 100.0)).collect();
            }
        });
    });
    opacity_edit
}

/// Кнопки внизу панели. Возвращает просьбу вставить картинку (`true` — как референс)
/// и просьбу сделать папку из выделенных слоёв.
fn bottom_bar(app: &UDrawApp, ui: &mut egui::Ui, commands: &mut Vec<Box<dyn Command>>) -> (Option<bool>, bool) {
    let doc = &app.doc.doc;
    let active = app.active_layer;
    let removed = &app.layers_panel.selected;
    let mut picture = None;
    let mut new_folder = false;
    ui.allocate_ui_with_layout(
        Vec2::new(ui.available_width(), theme::HEADER_HEIGHT),
        egui::Layout::right_to_left(egui::Align::Center),
        |ui| {
            ui.add_space(PANEL_MARGIN - 4.0);
            let can_remove = can_remove(doc, removed);
            if widgets::icon_button(ui, icons::TRASH, can_remove, tr("Удалить слой или папку")).clicked() && can_remove
            {
                commands.extend(remove_commands(&outermost(doc, &all_rows(doc), removed)));
            }
            let folder_tip = tr("Новая папка: выделенные слои переносятся в неё (Ctrl+G)");
            if widgets::icon_button(ui, icons::FOLDER_PLUS, true, folder_tip).clicked() {
                new_folder = true;
            }
            if widgets::icon_button(ui, icons::LAYER_PLUS, true, tr("Новый слой")).clicked() {
                let (parent, index) = insert_place(doc, active);
                let name = doc.unique_layer_name(tr("Слой"));
                commands.push(Box::new(AddNode::new("новый слой", Node::layer(name), parent, index)));
            }
            ui.separator();
            if widgets::icon_button(
                ui,
                icons::REFERENCE,
                true,
                tr("Добавить референс: картинка для обрисовки в отдельном слое"),
            )
            .clicked()
            {
                picture = Some(true);
            }
            let can_insert = app.drawing_layer().is_some();
            if widgets::icon_button(ui, icons::PHOTO_PLUS, can_insert, tr("Добавить картинку в активный слой"))
                .clicked()
                && can_insert
            {
                picture = Some(false);
            }
        },
    );
    (picture, new_folder)
}

/// Переносит в панель выделение, сделанное на холсте: отмечены все слои
/// выделенных фигур. Пустое выделение оставляет отмеченным только активный слой.
fn sync_with_canvas(app: &mut UDrawApp) {
    let doc = &app.doc.doc;
    let panel = &mut app.layers_panel;
    if app.selection != panel.seen_selection {
        panel.seen_selection.clone_from(&app.selection);
        let layers = layers_of_shapes(doc, &app.selection);
        // выбрали на холсте — папки с выбранным раскрываются, чтобы было видно, где оно
        panel.reveal = !layers.is_empty();
        for &layer in &layers {
            let mut up = doc.node(layer).and_then(|n| n.parent);
            while let Some(id) = up {
                panel.collapsed.remove(&id);
                up = doc.node(id).and_then(|n| n.parent);
            }
        }
        if let Some(&last) = layers.last() {
            let active = app.active_layer.filter(|a| layers.contains(a)).unwrap_or(last);
            app.active_layer = Some(active);
            panel.anchor = Some(active);
            panel.selected = layers;
        } else {
            panel.selected.clear();
        }
    }
    panel.keep_active_selected(doc, app.active_layer);
}

impl LayersPanel {
    /// Чистит выделение от удалённых узлов и держит активный слой внутри него:
    /// активный слой меняют и вне панели (выбор фигуры на холсте, новый слой).
    /// Выделение слоёв можно снять щелчком по пустому месту, но смена активного
    /// слоя вне панели снова выделяет его.
    fn keep_active_selected(&mut self, doc: &Document, active: Option<NodeId>) {
        self.selected.retain(|&id| doc.node(id).is_some_and(Node::is_layer));
        if active == self.seen_active {
            return;
        }
        self.seen_active = active;
        match active {
            Some(a) if !self.selected.contains(&a) => {
                self.selected = vec![a];
                self.anchor = Some(a);
            }
            None => self.selected.clear(),
            Some(_) => {}
        }
    }

    /// Перерисовывает устаревшие миниатюры, но не чаще [`THUMB_INTERVAL`].
    fn refresh_thumbs(&mut self, ctx: &egui::Context, doc: &Document) {
        let now = ctx.input(|i| i.time);
        let layers = doc.drawing_layers();
        self.thumbs.retain(|id, _| layers.contains(id));
        let mut stale: Vec<NodeId> =
            layers.into_iter().filter(|id| self.thumbs.get(id).is_none_or(|(rev, _)| *rev != doc.revision())).collect();
        if stale.is_empty() {
            return;
        }
        let waited = now - self.thumbs_time;
        if waited < THUMB_INTERVAL && stale.iter().all(|id| self.thumbs.contains_key(id)) {
            ctx.request_repaint_after(std::time::Duration::from_secs_f64(THUMB_INTERVAL - waited));
            return;
        }
        // Миниатюр может быть много: за кадр рисуется, сколько успеется, самые старые — первыми
        // (ревизии растут), активный слой — сразу.
        stale.sort_by_key(|id| (Some(*id) != self.seen_active, self.thumbs.get(id).map(|(rev, _)| *rev)));
        let started = std::time::Instant::now();
        let mut left = stale.len();
        for id in stale {
            let texture = render_thumb(ctx, doc, id);
            self.thumbs.insert(id, (doc.revision(), texture));
            left -= 1;
            if left > 0 && started.elapsed() > THUMBS_BUDGET {
                ctx.request_repaint();
                return;
            }
        }
        self.thumbs_time = now;
    }

    /// Миниатюра: холст в пропорциях документа на шахматке или его фоне.
    fn paint_thumb(&self, ui: &egui::Ui, rect: Rect, doc: &Document, id: NodeId) {
        let p = theme::palette(ui.ctx());
        let inner = fit_rect(rect, doc);
        let painter = ui.painter();
        match doc.canvas.background {
            Some(bg) => {
                let [r, g, b, a] = bg.to_rgba8();
                painter.rect_filled(inner, 0.0, Color32::from_rgba_unmultiplied(r, g, b, a));
            }
            None => paint_checker(painter, inner),
        }
        if let Some((_, texture)) = self.thumbs.get(&id) {
            let uv = Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0));
            painter.image(texture.id(), inner, uv, Color32::WHITE);
        }
        painter.rect_stroke(inner, 0.0, Stroke::new(1.0, p.separator), egui::StrokeKind::Outside);
    }
}

/// Прямоугольник в пропорциях холста, вписанный в `rect`.
fn fit_rect(rect: Rect, doc: &Document) -> Rect {
    #[allow(clippy::cast_precision_loss)]
    let aspect = doc.canvas.width.max(1) as f32 / doc.canvas.height.max(1) as f32;
    let size = if aspect > rect.width() / rect.height() {
        Vec2::new(rect.width(), rect.width() / aspect)
    } else {
        Vec2::new(rect.height() * aspect, rect.height())
    };
    Rect::from_center_size(rect.center(), size)
}

fn paint_checker(painter: &egui::Painter, rect: Rect) {
    painter.rect_filled(rect, 0.0, Color32::WHITE);
    let cell = 4.0;
    let painter = painter.with_clip_rect(rect.intersect(painter.clip_rect()));
    let (mut y, mut row) = (rect.top(), 0);
    while y < rect.bottom() {
        let mut x = rect.left() + if row % 2 == 0 { 0.0 } else { cell };
        while x < rect.right() {
            painter.rect_filled(Rect::from_min_size(Pos2::new(x, y), Vec2::splat(cell)), 0.0, Color32::from_gray(210));
            x += cell * 2.0;
        }
        y += cell;
        row += 1;
    }
}

/// Свои фигуры слоя на прозрачном фоне, в двойном разрешении миниатюры.
fn render_thumb(ctx: &egui::Context, doc: &Document, id: NodeId) -> TextureHandle {
    let opts = SceneOptions {
        background: false,
        hidden_layers: true,
        layer_effects: false,
        focus: None,
        references: true,
        own: true,
        clip: false,
    };
    let ops = build_layer(doc, id, opts);
    let scale = 2.0 * ctx.pixels_per_point();
    let size = fit_rect(Rect::from_min_size(Pos2::ZERO, THUMB), doc).size() * scale;
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let (w, h) = (size.x.round().max(1.0) as u32, size.y.round().max(1.0) as u32);
    let k = f64::from(w) / f64::from(doc.canvas.width.max(1));
    let image = render_to_pixmap(&ops, w, h, Affine::scale(k)).map_or_else(
        || egui::ColorImage::new([1, 1], vec![Color32::TRANSPARENT]),
        |pixmap| egui::ColorImage::from_rgba_premultiplied([w as usize, h as usize], pixmap.data()),
    );
    ctx.load_texture(format!("layer-thumb-{}", id.raw()), image, TextureOptions::LINEAR)
}

#[cfg(test)]
mod tests {
    use super::*;
    use ud_model::History;

    #[test]
    fn drop_places_account_for_removal() {
        let mut doc = Document::default();
        let mut history = History::default();
        for name in ["b", "c"] {
            history.execute(&mut doc, Box::new(AddNode::new("", Node::layer(name), None, None))).unwrap();
        }
        history.execute(&mut doc, Box::new(AddNode::new("", Node::folder("f"), None, None))).unwrap();
        let [a, b, c, f] = [doc.layers()[0], doc.layers()[1], doc.layers()[2], doc.layers()[3]];
        // «a» над «c»: c на индексе 2, после изъятия «a» — на 1, значит «a» встаёт на 2.
        assert_eq!(drop_place(&doc, a, DropTarget::Above(c)), Some((None, 2)));
        assert_eq!(drop_place(&doc, a, DropTarget::Below(b)), None, "место не меняется");
        assert_eq!(drop_place(&doc, c, DropTarget::Into(f)), Some((Some(f), 0)));
        assert_eq!(drop_place(&doc, f, DropTarget::Into(f)), None);
    }

    fn ids(n: usize) -> Vec<NodeId> {
        let mut doc = Document::default();
        let mut history = History::default();
        for _ in 0..n {
            history.execute(&mut doc, Box::new(AddNode::new("", Node::layer("x"), None, None))).unwrap();
        }
        doc.layers().to_vec()
    }

    #[test]
    fn click_modes_change_selection() {
        let order = ids(5);
        let [a, b, c, d, _] = [order[0], order[1], order[2], order[3], order[4]];
        assert_eq!(click_selection(&order, &[a, b], Some(a), Some(a), c, ClickMode::Replace), (vec![c], c));
        assert_eq!(click_selection(&order, &[a], Some(a), Some(a), c, ClickMode::Toggle), (vec![a, c], c));
        // Снятие неактивного слоя оставляет активный, снятие активного — делает активным последний.
        assert_eq!(click_selection(&order, &[a, c], Some(a), Some(c), a, ClickMode::Toggle), (vec![c], c));
        assert_eq!(click_selection(&order, &[a, c], Some(a), Some(c), c, ClickMode::Toggle), (vec![a], a));
        assert_eq!(click_selection(&order, &[a], Some(a), Some(a), a, ClickMode::Toggle), (vec![a], a));
        assert_eq!(click_selection(&order, &[d], Some(d), Some(d), b, ClickMode::Range), (vec![b, c, d], b));
        assert_eq!(click_selection(&order, &[], None, None, b, ClickMode::Range), (vec![b], b));
    }

    #[test]
    fn selection_links_layers_and_shapes() {
        let mut doc = Document::default();
        let mut history = History::default();
        let rect = ud_model::Primitive::rect(ud_model::kurbo::Rect::new(0.0, 0.0, 1.0, 1.0));
        let shape = || Node::shape("s", ud_model::Geometry::Primitive(rect.clone()), ud_model::Style::default());
        history.execute(&mut doc, Box::new(AddNode::new("", Node::layer("b"), None, None))).unwrap();
        history.execute(&mut doc, Box::new(AddNode::new("", Node::folder("f"), None, None))).unwrap();
        let n = doc.layers().len();
        let [a, b, f] = [3, 2, 1].map(|k| doc.layers()[n - k]);
        history.execute(&mut doc, Box::new(AddNode::new("", Node::layer("c"), Some(f), None))).unwrap();
        let c = doc.children_of(Some(f))[0];
        for layer in [a, a, b, c] {
            history.execute(&mut doc, Box::new(AddNode::new("", shape(), Some(layer), None))).unwrap();
        }
        let [s1, s2] = [doc.shapes_in(a)[0], doc.shapes_in(a)[1]];
        let (s3, s4) = (doc.shapes_in(b)[0], doc.shapes_in(c)[0]);
        let order: Vec<NodeId> = rows(&doc, &HashSet::new()).into_iter().map(|r| r.id).collect();

        assert_eq!(layers_of_shapes(&doc, &[s4, s1, s2]), vec![c, a]);
        assert_eq!(objects_of_layers(&doc, &order, &[a, b]).len(), 3);
        // Папка и её слой вместе не дают повторов.
        assert_eq!(objects_of_layers(&doc, &order, &[f, c]), vec![s4]);
        // Фигуры заблокированного слоя не выделяются.
        doc.set_locked(b, true).unwrap();
        assert!(!objects_of_layers(&doc, &order, &[b]).contains(&s3));
    }

    #[test]
    fn several_layers_move_together() {
        let mut doc = Document::default();
        let mut history = History::default();
        for name in ["a", "b", "c", "d"] {
            history.execute(&mut doc, Box::new(AddNode::new("", Node::layer(name), None, None))).unwrap();
        }
        history.execute(&mut doc, Box::new(AddNode::new("", Node::folder("f"), None, None))).unwrap();
        // В новом документе уже есть слой: берём пять последних.
        let n = doc.layers().len();
        let [a, b, c, d, f] = [5, 4, 3, 2, 1].map(|k| doc.layers()[n - k]);
        let order: Vec<NodeId> = rows(&doc, &HashSet::new()).into_iter().map(|r| r.id).collect();
        // Сверху вниз: f, d, c, b, a. «d» и «b» — в папку, порядок сохраняется.
        let moved = outermost(&doc, &order, &[b, d]);
        assert_eq!(moved, vec![d, b]);
        for cmd in move_commands(&doc, &moved, DropTarget::Into(f)) {
            history.execute(&mut doc, cmd).unwrap();
        }
        assert_eq!(doc.children_of(Some(f)), &[b, d]);
        assert!(doc.layers().ends_with(&[a, c, f]));
        // Папку нельзя бросить внутрь самой себя вместе с её слоями.
        assert!(outermost(&doc, &order, &[f, d]) == vec![f]);
        assert!(move_commands(&doc, &[f], DropTarget::Above(d)).is_empty());
    }
}
