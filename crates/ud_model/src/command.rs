use crate::document::{Document, Node, NodeId};

/// Атомарное обратимое изменение документа.
pub trait Command: std::fmt::Debug + Send {
    /// Название для меню «Отменить …».
    fn label(&self) -> &str;
    fn apply(&mut self, doc: &mut Document);
    fn revert(&mut self, doc: &mut Document);
}

/// Добавляет узел в контейнер. Повторное применение после отмены возвращает тот же `NodeId`.
#[derive(Debug)]
pub struct AddNode {
    parent: Option<NodeId>,
    index: usize,
    pending: Option<Node>,
    id: Option<NodeId>,
}

impl AddNode {
    /// `parent: None` — слой верхнего уровня; `index: usize::MAX` — в конец (наверх стопки).
    pub fn new(parent: Option<NodeId>, index: usize, node: Node) -> Self {
        Self {
            parent,
            index,
            pending: Some(node),
            id: None,
        }
    }

    pub fn id(&self) -> Option<NodeId> {
        self.id
    }
}

impl Command for AddNode {
    fn label(&self) -> &str {
        "Добавить объект"
    }

    fn apply(&mut self, doc: &mut Document) {
        let id = match (self.id, self.pending.take()) {
            (Some(id), _) => id,
            (None, Some(node)) => doc.nodes.insert(node),
            (None, None) => return,
        };
        self.id = Some(id);
        doc.link(id, self.parent, self.index);
    }

    fn revert(&mut self, doc: &mut Document) {
        if let Some(id) = self.id {
            doc.unlink(id);
        }
    }
}

/// Убирает узел из дерева. Сам узел остаётся в арене, чтобы отмена вернула его с тем же ключом.
#[derive(Debug)]
pub struct RemoveNode {
    id: NodeId,
    place: Option<(Option<NodeId>, usize)>,
}

impl RemoveNode {
    pub fn new(id: NodeId) -> Self {
        Self { id, place: None }
    }
}

impl Command for RemoveNode {
    fn label(&self) -> &str {
        "Удалить объект"
    }

    fn apply(&mut self, doc: &mut Document) {
        self.place = doc.unlink(self.id);
    }

    fn revert(&mut self, doc: &mut Document) {
        if let Some((parent, index)) = self.place.take() {
            doc.link(self.id, parent, index);
        }
    }
}

#[derive(Debug)]
pub struct SetVisible {
    id: NodeId,
    visible: bool,
    previous: Option<bool>,
}

impl SetVisible {
    pub fn new(id: NodeId, visible: bool) -> Self {
        Self {
            id,
            visible,
            previous: None,
        }
    }
}

impl Command for SetVisible {
    fn label(&self) -> &str {
        "Видимость"
    }

    fn apply(&mut self, doc: &mut Document) {
        if let Some(node) = doc.node_mut(self.id) {
            self.previous = Some(std::mem::replace(&mut node.visible, self.visible));
            doc.touch();
        }
    }

    fn revert(&mut self, doc: &mut Document) {
        if let (Some(prev), Some(node)) = (self.previous, doc.node_mut(self.id)) {
            node.visible = prev;
            doc.touch();
        }
    }
}

/// Стек отмены и повтора.
#[derive(Debug, Default)]
pub struct History {
    undo: Vec<Box<dyn Command>>,
    redo: Vec<Box<dyn Command>>,
}

impl History {
    /// Применяет команду и кладёт её в историю; ветка повтора сбрасывается.
    pub fn execute(&mut self, doc: &mut Document, mut command: Box<dyn Command>) {
        command.apply(doc);
        self.undo.push(command);
        self.redo.clear();
    }

    pub fn undo(&mut self, doc: &mut Document) -> bool {
        let Some(mut command) = self.undo.pop() else {
            return false;
        };
        command.revert(doc);
        self.redo.push(command);
        true
    }

    pub fn redo(&mut self, doc: &mut Document) -> bool {
        let Some(mut command) = self.redo.pop() else {
            return false;
        };
        command.apply(doc);
        self.undo.push(command);
        true
    }

    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }

    pub fn undo_label(&self) -> Option<&str> {
        self.undo.last().map(|c| c.label())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Geometry, Primitive, Rgba, Style};
    use kurbo::Rect;

    fn circle() -> Node {
        let rect = Rect::new(0.0, 0.0, 10.0, 10.0);
        Node::shape(
            "Круг",
            Geometry::Primitive(Primitive::Ellipse { rect }),
            Style::fill(Rgba::BLACK),
        )
    }

    #[test]
    fn undo_redo_keeps_node_id() {
        let mut doc = Document::default();
        let layer = doc.root_layers[0];
        let mut history = History::default();

        history.execute(
            &mut doc,
            Box::new(AddNode::new(Some(layer), usize::MAX, circle())),
        );
        let id = doc.children_of(Some(layer))[0];

        assert!(history.undo(&mut doc));
        assert!(doc.children_of(Some(layer)).is_empty());
        assert!(history.redo(&mut doc));
        assert_eq!(doc.children_of(Some(layer)), &[id]);

        history.execute(&mut doc, Box::new(RemoveNode::new(id)));
        assert!(doc.children_of(Some(layer)).is_empty());
        history.undo(&mut doc);
        assert_eq!(doc.children_of(Some(layer)), &[id]);
    }

    #[test]
    fn new_command_clears_redo() {
        let mut doc = Document::default();
        let layer = doc.root_layers[0];
        let mut history = History::default();
        history.execute(&mut doc, Box::new(AddNode::new(Some(layer), 0, circle())));
        history.undo(&mut doc);
        history.execute(&mut doc, Box::new(AddNode::new(Some(layer), 0, circle())));
        assert!(!history.can_redo());
    }
}
