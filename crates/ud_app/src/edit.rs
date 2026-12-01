//! Действия с выделением: буфер обмена, порядок, трансформация, «Разложить
//! по слоям». Меню «Правка» и контекстное меню холста строятся отсюда.

use crate::app::UDrawApp;
use crate::i18n::{tf, tr};
use eframe::egui;
use std::f64::consts::{FRAC_PI_2, PI};
use ud_model::command::{AddNode, RemoveNode, ReorderChildren, ReparentNode, TranslateNodes};
use ud_model::kurbo::{Affine, Vec2};
use ud_model::{Command, Document, GroupKey, Node, NodeId};
use ud_tools::transform::transform_about_center;

/// Сдвиг вставленных фигур, чтобы копия не легла ровно на оригинал.
const PASTE_OFFSET: f64 = 10.0;

/// Порядок фигур внутри слоя.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Arrange {
    ToFront,
    Forward,
    Backward,
    ToBack,
}

impl Arrange {
    const ALL: [(Self, &'static str, &'static str); 4] = [
        (Self::ToFront, "На передний план", "Ctrl+Shift+]"),
        (Self::Forward, "Переместить вперёд", "Ctrl+]"),
        (Self::Backward, "Переместить назад", "Ctrl+["),
        (Self::ToBack, "На задний план", "Ctrl+Shift+["),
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

/// Фигуры, вставленные последним шагом: новые дети слоя по сравнению с `before`.
fn new_children(doc: &Document, layer: NodeId, before: &[NodeId]) -> Vec<NodeId> {
    doc.children_of(Some(layer)).iter().copied().filter(|id| !before.contains(id)).collect()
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

    pub(crate) fn copy(&mut self) {
        let doc = &self.doc.doc;
        let nodes: Vec<Node> = by_parent(doc, &self.selection)
            .into_iter()
            .flat_map(|(_, ids)| ids)
            .filter_map(|id| doc.node(id).cloned())
            .collect();
        if !nodes.is_empty() {
            self.clipboard_note = Some(tf("UDrawThis: фигур {}", &[&nodes.len()]));
            self.clipboard = Some(crate::transfer::NodeClip::new(doc, self.doc.uid(), nodes));
            self.paste_count = 0;
        }
    }

    pub(crate) fn cut(&mut self) {
        self.copy();
        self.delete_selection();
    }

    pub(crate) fn paste(&mut self) {
        let Some(layer) = self.drawing_layer() else {
            self.error("Выберите слой для вставки");
            return;
        };
        if self.clipboard.is_none() {
            return;
        }
        self.paste_count += 1;
        let shift = Vec2::splat(PASTE_OFFSET * f64::from(self.paste_count));
        let group = ud_tools::next_group();
        let nodes = self.clipboard_nodes(group);
        self.insert_copies(layer, nodes, shift, "вставка", group);
    }

    pub(crate) fn duplicate(&mut self) {
        let Some(layer) = self.drawing_layer() else { return };
        let doc = &self.doc.doc;
        let nodes: Vec<Node> = by_parent(doc, &self.selection)
            .into_iter()
            .flat_map(|(_, ids)| ids)
            .filter_map(|id| doc.node(id).cloned())
            .collect();
        self.insert_copies(layer, nodes, Vec2::splat(PASTE_OFFSET), "дублирование", ud_tools::next_group());
    }

    /// Добавляет копии узлов наверх слоя, сдвигает их и выделяет.
    fn insert_copies(&mut self, layer: NodeId, nodes: Vec<Node>, shift: Vec2, label: &'static str, group: GroupKey) {
        let before = self.doc.doc.children_of(Some(layer)).to_vec();
        let commands: Vec<Box<dyn Command>> = nodes
            .into_iter()
            .map(|node| Box::new(AddNode::new(label, node, Some(layer), None)) as Box<dyn Command>)
            .collect();
        self.execute_all(commands, Some(group));
        let added = new_children(&self.doc.doc, layer, &before);
        if shift != Vec2::ZERO && !added.is_empty() {
            self.execute_all(vec![Box::new(TranslateNodes::new(added.clone(), shift))], Some(group));
        }
        self.doc.history.seal();
        self.selection = added;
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

    pub(crate) fn select_all(&mut self) {
        let doc = &self.doc.doc;
        self.selection =
            ud_tools::hit::shapes_top_down(doc).into_iter().rev().filter(|&id| doc.is_editable(id)).collect();
    }

    pub(crate) fn select_all_in_layer(&mut self) {
        let doc = &self.doc.doc;
        let Some(layer) = self.active_layer else { return };
        self.selection = doc.shapes_in(layer).into_iter().filter(|&id| doc.is_editable(id)).collect();
    }

    pub(crate) fn arrange(&mut self, how: Arrange) {
        let doc = &self.doc.doc;
        let commands: Vec<Box<dyn Command>> = by_parent(doc, &self.selection)
            .into_iter()
            .filter_map(|(parent, ids)| {
                let order = doc.children_of(parent);
                let new = arranged(order, &ids, how);
                (new != order).then(|| Box::new(ReorderChildren::new(parent, new)) as Box<dyn Command>)
            })
            .collect();
        self.execute_all(commands, None);
    }

    /// Поворот или отражение выделения вокруг центра его габаритов.
    pub(crate) fn transform_selection(&mut self, label: &'static str, a: Affine) {
        if let Some(cmd) = transform_about_center(&self.doc.doc, &self.selection, label, a) {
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
            let Some(source) = parent else { continue };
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

/// Пункт меню с сочетанием клавиш справа.
fn item(ui: &mut egui::Ui, enabled: bool, text: &str, shortcut: &str) -> bool {
    let clicked = ui.add_enabled(enabled, egui::Button::new(tr(text)).shortcut_text(shortcut)).clicked();
    if clicked {
        ui.close();
    }
    clicked
}

/// Отменить/Повторить с подписью последнего действия.
pub fn history_items(app: &mut UDrawApp, ui: &mut egui::Ui) {
    let undo = app.doc.history.undo_label().map(|l| tf("Отменить {}", &[&tr(l)]));
    let enabled = undo.is_some();
    let text = undo.unwrap_or_else(|| tr("Отменить").to_owned());
    if ui.add_enabled(enabled, egui::Button::new(text).shortcut_text("Ctrl+Z")).clicked() {
        app.undo();
        ui.close();
    }
    let redo = app.doc.history.redo_label().map(|l| tf("Повторить {}", &[&tr(l)]));
    let enabled = redo.is_some();
    let text = redo.unwrap_or_else(|| tr("Повторить").to_owned());
    if ui.add_enabled(enabled, egui::Button::new(text).shortcut_text("Ctrl+Shift+Z")).clicked() {
        app.redo();
        ui.close();
    }
}

/// Пункты для выделения: общие для меню «Правка» и правой кнопки на холсте.
pub fn selection_items(app: &mut UDrawApp, ui: &mut egui::Ui) {
    let has = app.has_selection();
    let can_paste = app.clipboard.is_some() && app.drawing_layer().is_some();
    if item(ui, has, "Вырезать", "Ctrl+X") {
        app.cut();
    }
    if item(ui, has, "Копировать", "Ctrl+C") {
        app.copy();
    }
    if item(ui, can_paste, "Вставить", "Ctrl+V") {
        app.paste();
    }
    if item(ui, has, "Дублировать", "Ctrl+D") {
        app.duplicate();
    }
    if item(ui, has, "Удалить", "Delete") {
        app.delete_selection();
    }
    ui.separator();
    if item(ui, has, "Скопировать свойства", "") {
        app.copy_style();
    }
    if item(ui, has && app.style_clipboard.is_some(), "Вставить свойства", "") {
        app.paste_style();
    }
    ui.separator();
    ui.add_enabled_ui(has, |ui| {
        ui.menu_button(tr("Трансформировать"), |ui| {
            let transforms: [(&str, &'static str, Affine); 5] = [
                ("Повернуть на 90° по часовой", "поворот", Affine::rotate(FRAC_PI_2)),
                ("Повернуть на 90° против часовой", "поворот", Affine::rotate(-FRAC_PI_2)),
                ("Повернуть на 180°", "поворот", Affine::rotate(PI)),
                ("Отразить по горизонтали", "отражение", Affine::FLIP_X),
                ("Отразить по вертикали", "отражение", Affine::FLIP_Y),
            ];
            for (text, label, a) in transforms {
                if item(ui, true, text, "") {
                    app.transform_selection(label, a);
                }
            }
        });
        ui.menu_button(tr("Упорядочить"), |ui| {
            for (how, text, shortcut) in Arrange::ALL {
                if item(ui, true, text, shortcut) {
                    app.arrange(how);
                }
            }
        });
        ui.menu_button(tr("Переместить в слой"), |ui| {
            let doc = &app.doc.doc;
            let layers: Vec<(NodeId, String)> = doc
                .drawing_layers()
                .into_iter()
                .rev()
                .filter_map(|id| doc.node(id).map(|n| (id, n.name.clone())))
                .collect();
            for (id, name) in layers {
                if ui.button(name).clicked() {
                    app.move_selection_to_layer(id);
                    ui.close();
                }
            }
        });
    });
    ui.menu_button(tr("Выделить"), |ui| {
        if item(ui, true, "Все", "Ctrl+A") {
            app.select_all();
        }
        if item(ui, app.active_layer.is_some(), "Все в активном слое", "") {
            app.select_all_in_layer();
        }
        if item(ui, has, "Снять выделение", "Ctrl+Shift+A") {
            app.selection.clear();
        }
    });
    crate::pathfinder::menu_items(app, ui);
    ui.separator();
    if item(ui, has, "Разложить по слоям", "") {
        app.release_to_layers();
    }
}

/// Контекстное меню холста (правая кнопка), как в Illustrator.
pub fn context_menu(app: &mut UDrawApp, ui: &mut egui::Ui) {
    ui.set_min_width(240.0);
    history_items(app, ui);
    ui.separator();
    selection_items(app, ui);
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
