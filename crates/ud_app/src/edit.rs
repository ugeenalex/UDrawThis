//! Действия с выделением: буфер обмена, группы, порядок, трансформация,
//! «Разложить по слоям». Меню «Правка» и контекстное меню холста строятся отсюда.

use crate::app::UDrawApp;
use crate::i18n::{tf, tr};
use eframe::egui;
use uare_ui::menu::submenu;
use uare_ui::shortcuts as sc;
use ud_model::command::{AddNode, RemoveNode, ReorderChildren, ReparentNode, TranslateNodes};
use ud_model::kurbo::{Affine, Point, Vec2};
use ud_model::{Command, Document, GroupKey, Node, NodeId, NodeTree};
use ud_tools::transform::{mirror, rotate_by};

/// Сдвиг копии по Ctrl+D, чтобы она не легла ровно на оригинал.
const DUPLICATE_OFFSET: f64 = 10.0;

/// Порядок фигур внутри слоя.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Arrange {
    ToFront,
    Forward,
    Backward,
    ToBack,
}

impl Arrange {
    const ALL: [(Self, &'static str, sc::Shortcut); 4] = [
        (Self::ToFront, "На передний план", sc::BRING_TO_FRONT),
        (Self::Forward, "Переместить вперёд", sc::BRING_FORWARD),
        (Self::Backward, "Переместить назад", sc::SEND_BACKWARD),
        (Self::ToBack, "На задний план", sc::SEND_TO_BACK),
    ];
}

/// Новый порядок соседей (снизу вверх) после упорядочивания выбранных.
#[must_use]
pub fn arranged<T: Copy + PartialEq>(order: &[T], selected: &[T], how: Arrange) -> Vec<T> {
    let is_sel = |id: &T| selected.contains(id);
    match how {
        Arrange::ToFront => {
            order.iter().filter(|id| !is_sel(id)).chain(order.iter().filter(|id| is_sel(id))).copied().collect()
        }
        Arrange::ToBack => {
            order.iter().filter(|id| is_sel(id)).chain(order.iter().filter(|id| !is_sel(id))).copied().collect()
        }
        Arrange::Forward => {
            let mut out = order.to_vec();
            // Сверху вниз: выбранная фигура меняется местами с невыбранной над ней.
            for i in (0..out.len().saturating_sub(1)).rev() {
                if is_sel(&out[i]) && !is_sel(&out[i + 1]) {
                    out.swap(i, i + 1);
                }
            }
            out
        }
        Arrange::Backward => {
            let mut out = order.to_vec();
            for i in 1..out.len() {
                if is_sel(&out[i]) && !is_sel(&out[i - 1]) {
                    out.swap(i, i - 1);
                }
            }
            out
        }
    }
}

/// Выделенные редактируемые фигуры, сгруппированные по родителю (в порядке отрисовки).
fn by_parent(doc: &Document, ids: &[NodeId]) -> Vec<(Option<NodeId>, Vec<NodeId>)> {
    let mut groups: Vec<(Option<NodeId>, Vec<NodeId>)> = Vec::new();
    for &id in ids.iter().filter(|&&id| doc.is_editable(id)) {
        let Some(parent) = doc.node(id).map(|n| n.parent) else { continue };
        match groups.iter_mut().find(|(p, _)| *p == parent) {
            Some((_, list)) => list.push(id),
            None => groups.push((parent, vec![id])),
        }
    }
    for (parent, list) in &mut groups {
        let order = doc.children_of(*parent);
        list.sort_by_key(|id| order.iter().position(|x| x == id));
    }
    groups
}

/// Объекты, вставленные последним шагом: новые дети контейнера по сравнению с `before`.
fn new_children(doc: &Document, parent: NodeId, before: &[NodeId]) -> Vec<NodeId> {
    doc.children_of(Some(parent)).iter().copied().filter(|id| !before.contains(id)).collect()
}

/// Все узлы документа в порядке отрисовки (снизу вверх, в глубину).
fn paint_order(doc: &Document) -> Vec<NodeId> {
    fn walk(doc: &Document, ids: &[NodeId], out: &mut Vec<NodeId>) {
        for &id in ids {
            out.push(id);
            walk(doc, &doc.paint_children(Some(id)), out);
        }
    }
    let mut out = Vec::new();
    walk(doc, doc.layers(), &mut out);
    out
}

/// Редактируемые объекты выделения в порядке отрисовки, снизу вверх.
fn objects_in_paint_order(doc: &Document, ids: &[NodeId]) -> Vec<NodeId> {
    paint_order(doc).into_iter().filter(|id| ids.contains(id) && doc.is_editable(*id)).collect()
}

/// Копии выделенных объектов (с содержимым групп) в порядке отрисовки.
fn selection_trees(doc: &Document, ids: &[NodeId]) -> Vec<NodeTree> {
    objects_in_paint_order(doc, ids).into_iter().filter_map(|id| doc.tree(id)).collect()
}

/// Поворот или отражение выделения из меню и панели.
#[derive(Clone, Copy, Debug)]
pub(crate) enum Turn {
    /// На столько градусов по часовой.
    By(f64),
    Mirror(Affine),
}

impl UDrawApp {
    pub(crate) fn has_selection(&self) -> bool {
        self.selection.iter().any(|&id| self.doc.doc.is_editable(id))
    }

    /// Слой, куда вставлять и рисовать: активный, если это не папка.
    pub(crate) fn drawing_layer(&self) -> Option<NodeId> {
        let doc = &self.doc.doc;
        self.active_layer.filter(|&id| doc.node(id).is_some_and(|n| n.is_layer() && !n.is_folder()))
    }

    /// Куда добавлять новые объекты: в группу, в которую вошли, иначе в активный слой.
    pub(crate) fn insert_target(&self) -> Option<NodeId> {
        self.isolation.or_else(|| self.drawing_layer())
    }

    pub(crate) fn copy(&mut self) {
        let doc = &self.doc.doc;
        let nodes = selection_trees(doc, &self.selection);
        if !nodes.is_empty() {
            self.clipboard_note = Some(tf("UDrawThis: фигур {}", &[&nodes.len()]));
            self.clipboard = Some(crate::transfer::NodeClip::new(doc, self.doc.uid(), nodes));
        }
    }

    pub(crate) fn cut(&mut self) {
        self.copy();
        self.delete_selection();
    }

    /// Ctrl+V: объекты встают на то же место, где их скопировали, поверх
    /// активного слоя (или внутрь группы, в которую вошли).
    pub(crate) fn paste(&mut self) {
        let Some(target) = self.insert_target() else {
            self.error("Выберите слой для вставки");
            return;
        };
        if self.clipboard.is_none() {
            return;
        }
        let group = ud_tools::next_group();
        let nodes = self.clipboard_nodes(group);
        self.insert_copies(target, nodes, Vec2::ZERO, "вставка", group);
    }

    pub(crate) fn duplicate(&mut self) {
        let Some(target) = self.insert_target() else { return };
        let nodes = selection_trees(&self.doc.doc, &self.selection);
        let shift = Vec2::splat(DUPLICATE_OFFSET);
        self.insert_copies(target, nodes, shift, "дублирование", ud_tools::next_group());
    }

    /// Добавляет копии наверх контейнера, сдвигает их и выделяет.
    fn insert_copies(
        &mut self,
        parent: NodeId,
        nodes: Vec<NodeTree>,
        shift: Vec2,
        label: &'static str,
        group: GroupKey,
    ) {
        let before = self.doc.doc.children_of(Some(parent)).to_vec();
        let commands: Vec<Box<dyn Command>> = nodes
            .into_iter()
            .map(|tree| Box::new(AddNode::tree(label, tree, Some(parent), None)) as Box<dyn Command>)
            .collect();
        self.execute_all(commands, Some(group));
        let added = new_children(&self.doc.doc, parent, &before);
        if shift != Vec2::ZERO && !added.is_empty() {
            self.execute_all(vec![Box::new(TranslateNodes::new(added.clone(), shift))], Some(group));
        }
        self.doc.history.seal();
        self.select(added);
    }

    /// Alt+перетаскивание: копия каждого объекта встаёт прямо над ним, на то же
    /// место, и выделяется вместо оригинала. Шаг истории не закрывается: сдвиг
    /// копий тем же жестом `group` отменяется вместе с дублированием.
    pub(crate) fn duplicate_in_place(&mut self, group: GroupKey) {
        let doc = &self.doc.doc;
        let mut commands: Vec<Box<dyn Command>> = Vec::new();
        let mut parents: Vec<(NodeId, Vec<NodeId>)> = Vec::new();
        for (parent, ids) in by_parent(doc, &self.selection) {
            let Some(parent) = parent else { continue };
            let order = doc.children_of(Some(parent)).to_vec();
            // Сверху вниз: вставка над верхним объектом не сдвигает места нижних.
            for &id in ids.iter().rev() {
                let (Some(index), Some(tree)) = (order.iter().position(|&x| x == id), doc.tree(id)) else { continue };
                commands.push(Box::new(AddNode::tree("дублирование", tree, Some(parent), Some(index + 1))));
            }
            parents.push((parent, order));
        }
        self.execute_all(commands, Some(group));
        let doc = &self.doc.doc;
        // Выделение заменяется копиями напрямую: общая рамка папки сохраняется.
        self.selection = parents.iter().flat_map(|(parent, before)| new_children(doc, *parent, before)).collect();
    }

    /// Ctrl+G на холсте: выделенные объекты склеиваются в группу на месте верхнего из них.
    pub(crate) fn group_selection(&mut self) {
        let doc = &self.doc.doc;
        let objects = objects_in_paint_order(doc, &self.selection);
        let Some(&top) = objects.last() else { return };
        if objects.len() < 2 {
            self.info("Выделите два объекта или больше");
            return;
        }
        let Some((parent, index)) = doc.position_of(top) else { return };
        let Some(container) = parent else { return };
        let key = ud_tools::next_group();
        let before = doc.children_of(parent).to_vec();
        let add = AddNode::new("группировку", Node::group(tr("Группа")), parent, Some(index + 1));
        self.execute_all(vec![Box::new(add)], Some(key));
        let Some(&group) = new_children(&self.doc.doc, container, &before).first() else { return };
        let moves: Vec<Box<dyn Command>> = objects
            .iter()
            .enumerate()
            .map(|(i, &id)| Box::new(ReparentNode::new("группировку", id, Some(group), i)) as Box<dyn Command>)
            .collect();
        self.execute_all(moves, Some(key));
        self.doc.history.seal();
        self.select(vec![group]);
        self.active_layer = self.doc.doc.layer_of(group).or(self.active_layer);
    }

    /// Ctrl+U: выделенные группы распадаются на отдельные объекты на своём месте.
    pub(crate) fn ungroup_selection(&mut self) {
        let doc = &self.doc.doc;
        let groups: Vec<NodeId> = objects_in_paint_order(doc, &self.selection)
            .into_iter()
            .filter(|&id| doc.node(id).is_some_and(Node::is_group))
            .collect();
        if groups.is_empty() {
            return;
        }
        let key = ud_tools::next_group();
        let mut selection: Vec<NodeId> = self.selection.iter().copied().filter(|id| !groups.contains(id)).collect();
        for group in groups {
            let doc = &self.doc.doc;
            let Some((parent, index)) = doc.position_of(group) else { continue };
            let children = doc.children_of(Some(group)).to_vec();
            // Дети встают на место группы в прежнем порядке, сама группа удаляется.
            let mut commands: Vec<Box<dyn Command>> = children
                .iter()
                .enumerate()
                .map(|(i, &id)| {
                    Box::new(ReparentNode::new("разгруппировку", id, parent, index + i)) as Box<dyn Command>
                })
                .collect();
            // прозрачность группы переходит к её объектам
            let opacity = doc.node(group).map_or(1.0, |n| n.opacity);
            if opacity < 1.0 {
                commands.extend(children.iter().filter_map(|&id| {
                    let own = doc.node(id)?.opacity;
                    crate::appearance::opacity_command(doc, id, own * opacity)
                }));
            }
            commands.push(Box::new(RemoveNode::new(group)));
            self.execute_all(commands, Some(key));
            selection.extend(children);
        }
        self.doc.history.seal();
        self.select(selection);
    }

    /// Двойной щелчок по группе: работа только с её объектами, остальное бледнее.
    /// Выделяется объект группы под курсором.
    pub(crate) fn enter_group(&mut self, group: NodeId, pos: Point) {
        let doc = &self.doc.doc;
        let tol = 4.0 / self.canvas.view.zoom;
        let inner = ud_tools::hit::shape_at(doc, Some(group), pos, tol).map(|id| doc.object_of(id, Some(group)));
        self.isolation = Some(group);
        self.active_layer = doc.layer_of(group).or(self.active_layer);
        let name = doc.node(group).map_or_else(String::new, |n| n.name.clone());
        self.select(inner.into_iter().collect());
        self.info(tf("Группа «{}»: двойной щелчок мимо или Esc — выйти", &[&name]));
    }

    /// Выход из группы на уровень выше; сама группа остаётся выделенной.
    pub(crate) fn exit_isolation(&mut self) {
        let Some(group) = self.isolation else { return };
        let doc = &self.doc.doc;
        self.isolation = doc.node(group).and_then(|n| n.parent).filter(|&p| doc.node(p).is_some_and(Node::is_group));
        self.select(vec![group]);
        self.status = uare_ui::status::Status::default();
    }

    pub(crate) fn can_group(&self) -> bool {
        self.selection.iter().filter(|&&id| self.doc.doc.is_editable(id)).count() >= 2
    }

    pub(crate) fn can_ungroup(&self) -> bool {
        let doc = &self.doc.doc;
        self.selection.iter().any(|&id| doc.is_editable(id) && doc.node(id).is_some_and(Node::is_group))
    }

    pub(crate) fn delete_selection(&mut self) {
        let doc = &self.doc.doc;
        let commands: Vec<Box<dyn Command>> = self
            .selection
            .iter()
            .filter(|&&id| doc.is_editable(id))
            .map(|&id| Box::new(RemoveNode::new(id)) as Box<dyn Command>)
            .collect();
        self.execute_all(commands, None);
        self.selection.clear();
    }

    /// Ctrl+A: все объекты (внутри группы, в которую вошли, — её объекты).
    pub(crate) fn select_all(&mut self) {
        let doc = &self.doc.doc;
        let objects: Vec<NodeId> = match self.isolation {
            Some(group) => doc.children_of(Some(group)).to_vec(),
            None => doc.layers().iter().flat_map(|&layer| doc.objects_in(layer)).collect(),
        };
        let objects = objects.into_iter().filter(|&id| doc.is_editable(id)).collect();
        self.select(objects);
    }

    pub(crate) fn select_all_in_layer(&mut self) {
        let doc = &self.doc.doc;
        let Some(layer) = self.active_layer else { return };
        let objects = doc.objects_in(layer).into_iter().filter(|&id| doc.is_editable(id)).collect();
        self.isolation = None;
        self.select(objects);
    }

    pub(crate) fn arrange(&mut self, how: Arrange) {
        let doc = &self.doc.doc;
        let commands: Vec<Box<dyn Command>> = by_parent(doc, &self.selection)
            .into_iter()
            .filter_map(|(parent, ids)| {
                let order = &doc.paint_children(parent);
                let new = arranged(order, &ids, how);
                (new != *order).then(|| Box::new(ReorderChildren::new(parent, new)) as Box<dyn Command>)
            })
            .collect();
        self.execute_all(commands, None);
    }

    /// Поворот или отражение выделения на месте.
    pub(crate) fn turn_selection(&mut self, turn: Turn) {
        let (doc, ids) = (&self.doc.doc, &self.selection);
        let cmd = match turn {
            Turn::By(degrees) => rotate_by(doc, ids, degrees),
            Turn::Mirror(a) => mirror(doc, ids, a),
        };
        if let Some(cmd) = cmd {
            self.execute(Box::new(cmd));
        }
    }

    /// Переносит выделенные фигуры наверх другого слоя.
    pub(crate) fn move_selection_to_layer(&mut self, layer: NodeId) {
        let doc = &self.doc.doc;
        let top = doc.children_of(Some(layer)).len();
        let commands: Vec<Box<dyn Command>> = by_parent(doc, &self.selection)
            .into_iter()
            .filter(|(parent, _)| *parent != Some(layer))
            .flat_map(|(_, ids)| ids)
            .enumerate()
            .map(|(i, id)| Box::new(ReparentNode::new("перенос в слой", id, Some(layer), top + i)) as Box<dyn Command>)
            .collect();
        self.execute_all(commands, None);
        self.active_layer = Some(layer);
    }

    /// «Разложить по слоям»: каждая выделенная фигура — в свой новый слой над
    /// её слоем, в том же порядке отрисовки. Один шаг отмены.
    pub(crate) fn release_to_layers(&mut self) {
        let group = ud_tools::next_group();
        let mut created = Vec::new();
        for (parent, shapes) in by_parent(&self.doc.doc, &self.selection) {
            // Объекты внутри группы остаются в ней: слой нельзя положить в группу.
            let Some(source) = parent.filter(|&p| self.doc.doc.node(p).is_some_and(Node::is_layer)) else { continue };
            let Some((container, index)) = self.doc.doc.position_of(source) else { continue };
            let before = self.doc.doc.children_of(container).to_vec();
            let names = self.doc.doc.unique_layer_names(tr("Слой"), shapes.len());
            let adds: Vec<Box<dyn Command>> = names
                .into_iter()
                .enumerate()
                .map(|(i, name)| {
                    let node = Node::layer(name);
                    Box::new(AddNode::new("разложить по слоям", node, container, Some(index + 1 + i)))
                        as Box<dyn Command>
                })
                .collect();
            self.execute_all(adds, Some(group));
            let layers: Vec<NodeId> =
                self.doc.doc.children_of(container).iter().copied().filter(|id| !before.contains(id)).collect();
            let moves: Vec<Box<dyn Command>> = shapes
                .iter()
                .zip(&layers)
                .map(|(&shape, &layer)| {
                    Box::new(ReparentNode::new("разложить по слоям", shape, Some(layer), 0)) as Box<dyn Command>
                })
                .collect();
            self.execute_all(moves, Some(group));
            created.extend(layers);
        }
        self.doc.history.seal();
        if let Some(&top) = created.last() {
            self.active_layer = Some(top);
            self.info(tf("Создано слоёв: {}", &[&created.len()]));
        }
    }
}

/// Пункт меню в общем стиле `uare-ui`: название слева, сочетание справа; по клику меню закрывается.
pub(crate) fn item(ui: &mut egui::Ui, enabled: bool, text: &str, shortcut: &str) -> bool {
    uare_ui::menu::item_if(ui, enabled, tr(text), shortcut).clicked()
}

/// Отменить/Повторить с подписью последнего действия.
pub fn history_items(app: &mut UDrawApp, ui: &mut egui::Ui) {
    let undo = app.undo_label().map(|l| tf("Отменить {}", &[&tr(l)]));
    let text = undo.as_deref().unwrap_or_else(|| tr("Отменить"));
    if uare_ui::menu::action(ui, undo.is_some(), text, &sc::UNDO).clicked() {
        app.undo();
    }
    let redo = app.redo_label().map(|l| tf("Повторить {}", &[&tr(l)]));
    let text = redo.as_deref().unwrap_or_else(|| tr("Повторить"));
    if uare_ui::menu::action(ui, redo.is_some(), text, &sc::REDO).clicked() {
        app.redo();
    }
}

/// Пункты для выделения: общие для меню «Правка» и правой кнопки на холсте.
pub fn selection_items(app: &mut UDrawApp, ui: &mut egui::Ui) {
    let has = app.has_selection();
    let can_paste = app.clipboard.is_some() && app.insert_target().is_some();
    if item(ui, has, "Вырезать", &sc::CUT.label()) {
        app.cut();
    }
    if item(ui, has, "Копировать", &sc::COPY.label()) {
        app.copy();
    }
    if item(ui, can_paste, "Вставить", &sc::PASTE.label()) {
        app.paste();
    }
    if item(ui, has, "Дублировать", &sc::DUPLICATE.label()) {
        app.duplicate();
    }
    if item(ui, has, "Удалить", &sc::DELETE.label()) {
        app.delete_selection();
    }
    ui.separator();
    if item(ui, app.can_group(), "Сгруппировать", &sc::GROUP.label()) {
        app.group_selection();
    }
    if item(ui, app.can_ungroup(), "Разгруппировать", &sc::UNGROUP.label()) {
        app.ungroup_selection();
    }
    if app.isolation.is_some() && item(ui, true, "Выйти из группы", &sc::DESELECT.label()) {
        app.exit_isolation();
    }
    ui.separator();
    ui.add_enabled_ui(has, |ui| {
        submenu(ui, tr("Трансформировать"), |ui| {
            for (text, turn) in [
                ("Повернуть на 90° по часовой", Turn::By(90.0)),
                ("Повернуть на 90° против часовой", Turn::By(-90.0)),
                ("Повернуть на 180°", Turn::By(180.0)),
                ("Отразить по горизонтали", Turn::Mirror(Affine::FLIP_X)),
                ("Отразить по вертикали", Turn::Mirror(Affine::FLIP_Y)),
            ] {
                if item(ui, true, text, "") {
                    app.turn_selection(turn);
                }
            }
        });
        submenu(ui, tr("Упорядочить"), |ui| {
            for (how, text, shortcut) in Arrange::ALL {
                if item(ui, true, text, &shortcut.label()) {
                    app.arrange(how);
                }
            }
        });
    });
    ui.add_enabled_ui(crate::pathfinder::available(app), |ui| {
        submenu(ui, tr("Контуры"), |ui| crate::pathfinder::menu_items(app, ui));
    });
    ui.add_enabled_ui(has, |ui| {
        submenu(ui, tr("Слои"), |ui| layer_items(app, ui));
        submenu(ui, tr("Оформление"), |ui| {
            if item(ui, true, "Скопировать свойства", "") {
                app.copy_style();
            }
            if item(ui, app.style_clipboard.is_some(), "Вставить свойства", "") {
                app.paste_style();
            }
        });
    });
    submenu(ui, tr("Выделить"), |ui| {
        if item(ui, true, "Все", &sc::SELECT_ALL.label()) {
            app.select_all();
        }
        if item(ui, app.active_layer.is_some(), "Все в активном слое", "") {
            app.select_all_in_layer();
        }
        if item(ui, has, "Снять выделение", &sc::DESELECT.label()) {
            app.selection.clear();
        }
    });
}

/// Подменю «Слои»: разложить выделенное или перенести в один из слоёв.
fn layer_items(app: &mut UDrawApp, ui: &mut egui::Ui) {
    if item(ui, true, "Разложить по слоям", "") {
        app.release_to_layers();
    }
    ui.separator();
    submenu(ui, tr("Переместить в слой"), |ui| {
        let doc = &app.doc.doc;
        let layers: Vec<(NodeId, String)> = doc
            .drawing_layers()
            .into_iter()
            .rev()
            .filter_map(|id| doc.node(id).map(|n| (id, n.name.clone())))
            .collect();
        for (id, name) in layers {
            if uare_ui::menu::item(ui, &name, "").clicked() {
                app.move_selection_to_layer(id);
            }
        }
    });
}

/// Контекстное меню холста (правая кнопка), как в Illustrator.
pub fn context_menu(app: &mut UDrawApp, ui: &mut egui::Ui) {
    ui.set_min_width(240.0);
    history_items(app, ui);
    ui.separator();
    selection_items(app, ui);
    ui.separator();
    let selection = app.selection.clone();
    crate::export_dialog::menu_item(
        app,
        ui,
        "Экспортировать выделенное…",
        crate::export_dialog::ExportKind::Selection,
        selection,
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ids(raw: &[u64]) -> Vec<u64> {
        raw.to_vec()
    }

    #[test]
    fn arrange_orders() {
        let order = ids(&[1, 2, 3, 4]);
        let sel = ids(&[2]);
        assert_eq!(arranged(&order, &sel, Arrange::ToFront), ids(&[1, 3, 4, 2]));
        assert_eq!(arranged(&order, &sel, Arrange::ToBack), ids(&[2, 1, 3, 4]));
        assert_eq!(arranged(&order, &sel, Arrange::Forward), ids(&[1, 3, 2, 4]));
        assert_eq!(arranged(&order, &sel, Arrange::Backward), ids(&[2, 1, 3, 4]));
        // Две выбранные наверху стоят на месте при «вперёд».
        assert_eq!(arranged(&order, &ids(&[3, 4]), Arrange::Forward), order);
        assert_eq!(arranged(&order, &ids(&[1, 3]), Arrange::Forward), ids(&[2, 1, 4, 3]));
    }
}
