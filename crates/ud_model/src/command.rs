//! Команды — единственный способ изменить документ.

use crate::{Canvas, Document, DocumentError, Node, NodeId, NodeProps, RemovedSubtree};
use std::fmt::Debug;

pub type CommandError = DocumentError;

/// Обратимое изменение документа.
pub trait Command: Debug + Send {
    /// Подпись для меню «Отменить …».
    fn label(&self) -> &str;
    fn apply(&mut self, doc: &mut Document) -> Result<(), CommandError>;
    fn revert(&mut self, doc: &mut Document) -> Result<(), CommandError>;
}

#[derive(Debug)]
enum AddState {
    Pending(Node),
    Applied(NodeId),
    Reverted(RemovedSubtree),
    /// Временное состояние на время перехода; наружу не видно.
    Empty,
}

/// Добавить узел. Ключ выдаётся при первом применении и сохраняется при redo.
#[derive(Debug)]
pub struct AddNode {
    label: String,
    parent: Option<NodeId>,
    index: Option<usize>,
    state: AddState,
}

impl AddNode {
    #[must_use]
    pub fn new(label: impl Into<String>, node: Node, parent: Option<NodeId>, index: Option<usize>) -> Self {
        Self { label: label.into(), parent, index, state: AddState::Pending(node) }
    }

    /// Ключ созданного узла (после первого `apply`).
    #[must_use]
    pub fn created(&self) -> Option<NodeId> {
        match &self.state {
            AddState::Applied(id) => Some(*id),
            AddState::Reverted(sub) => Some(sub.root()),
            AddState::Pending(_) | AddState::Empty => None,
        }
    }
}

impl Command for AddNode {
    fn label(&self) -> &str {
        &self.label
    }

    fn apply(&mut self, doc: &mut Document) -> Result<(), CommandError> {
        self.state = match std::mem::replace(&mut self.state, AddState::Empty) {
            AddState::Pending(node) => AddState::Applied(doc.insert_node(node, self.parent, self.index)?),
            AddState::Reverted(sub) => {
                let id = sub.root();
                doc.attach_subtree(sub)?;
                AddState::Applied(id)
            }
            applied @ (AddState::Applied(_) | AddState::Empty) => applied,
        };
        Ok(())
    }

    fn revert(&mut self, doc: &mut Document) -> Result<(), CommandError> {
        if let AddState::Applied(id) = self.state {
            self.state = AddState::Reverted(doc.detach_subtree(id)?);
        }
        Ok(())
    }
}

/// Удалить узел с потомками.
#[derive(Debug)]
pub struct RemoveNode {
    id: NodeId,
    removed: Option<RemovedSubtree>,
}

impl RemoveNode {
    #[must_use]
    pub const fn new(id: NodeId) -> Self {
        Self { id, removed: None }
    }
}

impl Command for RemoveNode {
    fn label(&self) -> &str {
        "удаление"
    }

    fn apply(&mut self, doc: &mut Document) -> Result<(), CommandError> {
        self.removed = Some(doc.detach_subtree(self.id)?);
        Ok(())
    }

    fn revert(&mut self, doc: &mut Document) -> Result<(), CommandError> {
        if let Some(sub) = self.removed.take() {
            doc.attach_subtree(sub)?;
        }
        Ok(())
    }
}

/// Изменить свойства узла (имя, видимость, блокировку, прозрачность, режим).
/// Применение и отмена симметричны: значения меняются местами.
#[derive(Debug)]
pub struct SetNodeProps {
    id: NodeId,
    props: NodeProps,
}

impl SetNodeProps {
    #[must_use]
    pub const fn new(id: NodeId, props: NodeProps) -> Self {
        Self { id, props }
    }

    fn swap(&mut self, doc: &mut Document) -> Result<(), CommandError> {
        let node = doc.node_mut(self.id)?;
        let old = node.props();
        node.set_props(std::mem::replace(&mut self.props, old));
        doc.touch();
        Ok(())
    }
}

impl Command for SetNodeProps {
    fn label(&self) -> &str {
        "свойства слоя"
    }

    fn apply(&mut self, doc: &mut Document) -> Result<(), CommandError> {
        self.swap(doc)
    }

    fn revert(&mut self, doc: &mut Document) -> Result<(), CommandError> {
        self.swap(doc)
    }
}

/// Переставить узел среди соседей.
#[derive(Debug)]
pub struct MoveNode {
    id: NodeId,
    to: usize,
    from: Option<usize>,
}

impl MoveNode {
    #[must_use]
    pub const fn new(id: NodeId, to: usize) -> Self {
        Self { id, to, from: None }
    }
}

impl Command for MoveNode {
    fn label(&self) -> &str {
        "порядок слоёв"
    }

    fn apply(&mut self, doc: &mut Document) -> Result<(), CommandError> {
        self.from = Some(doc.move_node(self.id, self.to)?);
        Ok(())
    }

    fn revert(&mut self, doc: &mut Document) -> Result<(), CommandError> {
        if let Some(from) = self.from {
            doc.move_node(self.id, from)?;
        }
        Ok(())
    }
}

/// Изменить параметры холста.
#[derive(Debug)]
pub struct SetCanvas {
    canvas: Canvas,
}

impl SetCanvas {
    #[must_use]
    pub const fn new(canvas: Canvas) -> Self {
        Self { canvas }
    }

    fn swap(&mut self, doc: &mut Document) {
        std::mem::swap(&mut doc.canvas, &mut self.canvas);
        doc.touch();
    }
}

impl Command for SetCanvas {
    fn label(&self) -> &str {
        "размер холста"
    }

    fn apply(&mut self, doc: &mut Document) -> Result<(), CommandError> {
        self.swap(doc);
        Ok(())
    }

    fn revert(&mut self, doc: &mut Document) -> Result<(), CommandError> {
        self.swap(doc);
        Ok(())
    }
}
