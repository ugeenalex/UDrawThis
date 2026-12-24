//! Команды — единственный способ изменить документ.

use crate::{
    BrushDef, BrushFolder, BrushId, Canvas, Document, DocumentError, Effect, Geometry, Node, NodeId, NodeKind,
    NodeProps, NodeTree, Pose, RemovedSubtree, Style,
};
use kurbo::Vec2;
use std::any::Any;
use std::fmt::Debug;

pub type CommandError = DocumentError;

/// Обратимое изменение документа.
pub trait Command: Debug + Send + Any {
    /// Подпись для меню «Отменить …».
    fn label(&self) -> &str;
    fn apply(&mut self, doc: &mut Document) -> Result<(), CommandError>;
    fn revert(&mut self, doc: &mut Document) -> Result<(), CommandError>;
    /// Поглотить следующую, уже применённую команду того же жеста
    /// (перетаскивание), чтобы история не росла на каждое движение мыши.
    /// `true` — `next` больше не нужна.
    fn absorb(&mut self, _next: &dyn Command) -> bool {
        false
    }
}

// Узел ждёт применения один раз, а команд в истории немного: Box не нужен.
#[allow(clippy::large_enum_variant)]
#[derive(Debug)]
enum AddState {
    Pending(NodeTree),
    Applied(NodeId),
    Reverted(RemovedSubtree),
    /// Временное состояние на время перехода; наружу не видно.
    Empty,
}

/// Добавить узел (или поддерево). Ключи выдаются при первом применении и сохраняются при redo.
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
        Self::tree(label, NodeTree::leaf(node), parent, index)
    }

    /// Добавить узел вместе с потомками (вставка и дублирование групп).
    #[must_use]
    pub fn tree(label: impl Into<String>, tree: NodeTree, parent: Option<NodeId>, index: Option<usize>) -> Self {
        Self { label: label.into(), parent, index, state: AddState::Pending(tree) }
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
            AddState::Pending(tree) => AddState::Applied(doc.insert_tree(tree, self.parent, self.index)?),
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

/// Заменить список эффектов слоя или папки (добавление, удаление, правка параметров).
#[derive(Debug)]
pub struct SetEffects {
    label: &'static str,
    id: NodeId,
    effects: Vec<Effect>,
}

impl SetEffects {
    #[must_use]
    pub const fn new(label: &'static str, id: NodeId, effects: Vec<Effect>) -> Self {
        Self { label, id, effects }
    }

    fn swap(&mut self, doc: &mut Document) -> Result<(), CommandError> {
        let id = self.id;
        let slot = doc.node_mut(id)?.effects_mut().ok_or(DocumentError::NotALayer(id))?;
        std::mem::swap(slot, &mut self.effects);
        doc.touch();
        Ok(())
    }
}

impl Command for SetEffects {
    fn label(&self) -> &str {
        self.label
    }

    fn apply(&mut self, doc: &mut Document) -> Result<(), CommandError> {
        self.swap(doc)
    }

    fn revert(&mut self, doc: &mut Document) -> Result<(), CommandError> {
        self.swap(doc)
    }

    /// Ползунок шлёт команду каждый кадр: в шаге остаётся первая, она помнит исходный список.
    fn absorb(&mut self, next: &dyn Command) -> bool {
        (next as &dyn Any).downcast_ref::<Self>().is_some_and(|n| n.id == self.id)
    }
}

/// Сделать слой маской или обычным слоем.
#[derive(Debug)]
pub struct SetMask {
    id: NodeId,
    mask: bool,
}

impl SetMask {
    #[must_use]
    pub const fn new(id: NodeId, mask: bool) -> Self {
        Self { id, mask }
    }

    fn swap(&mut self, doc: &mut Document) -> Result<(), CommandError> {
        match &mut doc.node_mut(self.id)?.kind {
            NodeKind::Layer { folder: false, mask, .. } => std::mem::swap(mask, &mut self.mask),
            _ => return Err(DocumentError::NotALayer(self.id)),
        }
        doc.touch();
        Ok(())
    }
}

impl Command for SetMask {
    fn label(&self) -> &str {
        "маска"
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

/// Перенести узел к другому родителю (в папку, в другой слой) или в корень.
#[derive(Debug)]
pub struct ReparentNode {
    label: &'static str,
    id: NodeId,
    parent: Option<NodeId>,
    index: usize,
    from: Option<(Option<NodeId>, usize)>,
}

impl ReparentNode {
    #[must_use]
    pub const fn new(label: &'static str, id: NodeId, parent: Option<NodeId>, index: usize) -> Self {
        Self { label, id, parent, index, from: None }
    }
}

impl Command for ReparentNode {
    fn label(&self) -> &str {
        self.label
    }

    fn apply(&mut self, doc: &mut Document) -> Result<(), CommandError> {
        self.from = Some(doc.reparent(self.id, self.parent, self.index)?);
        Ok(())
    }

    fn revert(&mut self, doc: &mut Document) -> Result<(), CommandError> {
        if let Some((parent, index)) = self.from {
            doc.reparent(self.id, parent, index)?;
        }
        Ok(())
    }
}

/// Новый порядок детей одного родителя (упорядочивание фигур).
#[derive(Debug)]
pub struct ReorderChildren {
    parent: Option<NodeId>,
    order: Vec<NodeId>,
}

impl ReorderChildren {
    #[must_use]
    pub const fn new(parent: Option<NodeId>, order: Vec<NodeId>) -> Self {
        Self { parent, order }
    }

    fn swap(&mut self, doc: &mut Document) -> Result<(), CommandError> {
        self.order = doc.set_order(self.parent, self.order.clone())?;
        Ok(())
    }
}

impl Command for ReorderChildren {
    fn label(&self) -> &str {
        "порядок"
    }

    fn apply(&mut self, doc: &mut Document) -> Result<(), CommandError> {
        self.swap(doc)
    }

    fn revert(&mut self, doc: &mut Document) -> Result<(), CommandError> {
        self.swap(doc)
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

/// Заменить геометрию фигуры. Применение и отмена — обмен значениями.
#[derive(Debug)]
pub struct SetGeometry {
    id: NodeId,
    geometry: Geometry,
    label: &'static str,
}

impl SetGeometry {
    #[must_use]
    pub const fn new(id: NodeId, geometry: Geometry) -> Self {
        Self { id, geometry, label: "правка узлов" }
    }

    /// То же с подписью шага отмены (параметры фигуры, скругление).
    #[must_use]
    pub const fn labeled(id: NodeId, geometry: Geometry, label: &'static str) -> Self {
        Self { id, geometry, label }
    }

    fn swap(&mut self, doc: &mut Document) -> Result<(), CommandError> {
        std::mem::swap(doc.shape_mut(self.id)?.0, &mut self.geometry);
        doc.touch();
        Ok(())
    }
}

impl Command for SetGeometry {
    fn label(&self) -> &str {
        self.label
    }

    fn apply(&mut self, doc: &mut Document) -> Result<(), CommandError> {
        self.swap(doc)
    }

    fn revert(&mut self, doc: &mut Document) -> Result<(), CommandError> {
        self.swap(doc)
    }

    /// Первая команда жеста хранит исходную геометрию — её и достаточно.
    fn absorb(&mut self, next: &dyn Command) -> bool {
        (next as &dyn Any).downcast_ref::<Self>().is_some_and(|n| n.id == self.id)
    }
}

/// Заменить геометрию и стиль нескольких фигур сразу (трансформация выделения:
/// текстуры заливок едут вместе с фигурами).
/// В жесте поглощает следующие шаги с тем же набором фигур: хранится исходное состояние.
#[derive(Debug)]
pub struct SetGeometries {
    label: &'static str,
    items: Vec<(NodeId, Geometry, Style)>,
    /// Новые поворот и наклон фигур и групп.
    poses: Vec<(NodeId, Pose)>,
}

impl SetGeometries {
    #[must_use]
    pub const fn new(label: &'static str, items: Vec<(NodeId, Geometry, Style)>, poses: Vec<(NodeId, Pose)>) -> Self {
        Self { label, items, poses }
    }

    fn swap(&mut self, doc: &mut Document) -> Result<(), CommandError> {
        for (id, geometry, style) in &mut self.items {
            let (g, s) = doc.shape_mut(*id)?;
            std::mem::swap(g, geometry);
            std::mem::swap(s, style);
        }
        for (id, pose) in &mut self.poses {
            let node = doc.node_mut(*id)?;
            let old = node.pose();
            node.set_pose(std::mem::replace(pose, old));
        }
        doc.touch();
        Ok(())
    }
}

impl Command for SetGeometries {
    fn label(&self) -> &str {
        self.label
    }

    fn apply(&mut self, doc: &mut Document) -> Result<(), CommandError> {
        self.swap(doc)
    }

    fn revert(&mut self, doc: &mut Document) -> Result<(), CommandError> {
        self.swap(doc)
    }

    fn absorb(&mut self, next: &dyn Command) -> bool {
        (next as &dyn Any)
            .downcast_ref::<Self>()
            .is_some_and(|n| n.items.iter().map(|i| i.0).eq(self.items.iter().map(|i| i.0)))
    }
}

/// Заменить стиль фигуры.
#[derive(Debug)]
pub struct SetStyle {
    id: NodeId,
    style: Style,
}

impl SetStyle {
    #[must_use]
    pub const fn new(id: NodeId, style: Style) -> Self {
        Self { id, style }
    }

    fn swap(&mut self, doc: &mut Document) -> Result<(), CommandError> {
        std::mem::swap(doc.shape_mut(self.id)?.1, &mut self.style);
        doc.touch();
        Ok(())
    }
}

impl Command for SetStyle {
    fn label(&self) -> &str {
        "стиль"
    }

    fn apply(&mut self, doc: &mut Document) -> Result<(), CommandError> {
        self.swap(doc)
    }

    fn revert(&mut self, doc: &mut Document) -> Result<(), CommandError> {
        self.swap(doc)
    }
}

/// Сдвинуть фигуры (для слоя — все фигуры внутри).
#[derive(Debug)]
pub struct TranslateNodes {
    ids: Vec<NodeId>,
    delta: Vec2,
}

impl TranslateNodes {
    #[must_use]
    pub fn new(ids: Vec<NodeId>, delta: Vec2) -> Self {
        Self { ids, delta }
    }

    fn shift(&self, doc: &mut Document, delta: Vec2) -> Result<(), CommandError> {
        let mut shapes: Vec<NodeId> = self.ids.iter().flat_map(|&id| doc.shapes_in(id)).collect();
        // Слой и фигура внутри него могут быть выделены вместе — двигаем один раз.
        shapes.sort_unstable();
        shapes.dedup();
        for id in shapes {
            let (geometry, style) = doc.shape_mut(id)?;
            geometry.translate(delta);
            *style = style.clone().translated(delta);
        }
        doc.touch();
        Ok(())
    }
}

impl Command for TranslateNodes {
    fn label(&self) -> &str {
        "перемещение"
    }

    fn apply(&mut self, doc: &mut Document) -> Result<(), CommandError> {
        self.shift(doc, self.delta)
    }

    fn revert(&mut self, doc: &mut Document) -> Result<(), CommandError> {
        self.shift(doc, -self.delta)
    }

    fn absorb(&mut self, next: &dyn Command) -> bool {
        let Some(n) = (next as &dyn Any).downcast_ref::<Self>() else {
            return false;
        };
        if n.ids != self.ids {
            return false;
        }
        self.delta += n.delta;
        true
    }
}

#[derive(Debug)]
enum BrushSlot {
    Pending(BrushDef),
    Present(BrushId),
    Absent(BrushId, BrushDef),
    Empty,
}

/// Добавить кисть в документ.
#[derive(Debug)]
pub struct AddBrush {
    slot: BrushSlot,
}

impl AddBrush {
    #[must_use]
    pub const fn new(brush: BrushDef) -> Self {
        Self { slot: BrushSlot::Pending(brush) }
    }

    /// Ключ созданной кисти (после первого `apply`).
    #[must_use]
    pub const fn created(&self) -> Option<BrushId> {
        match self.slot {
            BrushSlot::Present(id) | BrushSlot::Absent(id, _) => Some(id),
            BrushSlot::Pending(_) | BrushSlot::Empty => None,
        }
    }
}

impl Command for AddBrush {
    fn label(&self) -> &str {
        "новая кисть"
    }

    fn apply(&mut self, doc: &mut Document) -> Result<(), CommandError> {
        self.slot = match std::mem::replace(&mut self.slot, BrushSlot::Empty) {
            BrushSlot::Pending(def) => BrushSlot::Present(doc.insert_brush(def)),
            BrushSlot::Absent(id, def) => {
                doc.restore_brush(id, def);
                BrushSlot::Present(id)
            }
            other => other,
        };
        Ok(())
    }

    fn revert(&mut self, doc: &mut Document) -> Result<(), CommandError> {
        if let BrushSlot::Present(id) = self.slot {
            self.slot = BrushSlot::Absent(id, doc.take_brush(id)?);
        }
        Ok(())
    }
}

/// Удалить кисть. Фигуры с ней рисуются простой обводкой, пока кисть не вернут.
#[derive(Debug)]
pub struct RemoveBrush {
    id: BrushId,
    removed: Option<BrushDef>,
}

impl RemoveBrush {
    #[must_use]
    pub const fn new(id: BrushId) -> Self {
        Self { id, removed: None }
    }
}

impl Command for RemoveBrush {
    fn label(&self) -> &str {
        "удаление кисти"
    }

    fn apply(&mut self, doc: &mut Document) -> Result<(), CommandError> {
        self.removed = Some(doc.take_brush(self.id)?);
        Ok(())
    }

    fn revert(&mut self, doc: &mut Document) -> Result<(), CommandError> {
        if let Some(def) = self.removed.take() {
            doc.restore_brush(self.id, def);
        }
        Ok(())
    }
}

/// Заменить папки списка кистей: создать, переименовать, удалить, разложить кисти.
#[derive(Debug)]
pub struct SetBrushFolders {
    label: &'static str,
    folders: Vec<BrushFolder>,
}

impl SetBrushFolders {
    #[must_use]
    pub const fn new(label: &'static str, folders: Vec<BrushFolder>) -> Self {
        Self { label, folders }
    }

    fn swap(&mut self, doc: &mut Document) {
        std::mem::swap(doc.brush_folders_mut(), &mut self.folders);
        doc.touch();
    }
}

impl Command for SetBrushFolders {
    fn label(&self) -> &str {
        self.label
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

/// Изменить параметры кисти.
#[derive(Debug)]
pub struct SetBrush {
    id: BrushId,
    def: BrushDef,
}

impl SetBrush {
    #[must_use]
    pub const fn new(id: BrushId, def: BrushDef) -> Self {
        Self { id, def }
    }

    fn swap(&mut self, doc: &mut Document) -> Result<(), CommandError> {
        std::mem::swap(doc.brush_mut(self.id)?, &mut self.def);
        doc.touch();
        Ok(())
    }
}

impl Command for SetBrush {
    fn label(&self) -> &str {
        "параметры кисти"
    }

    fn apply(&mut self, doc: &mut Document) -> Result<(), CommandError> {
        self.swap(doc)
    }

    fn revert(&mut self, doc: &mut Document) -> Result<(), CommandError> {
        self.swap(doc)
    }

    fn absorb(&mut self, next: &dyn Command) -> bool {
        (next as &dyn Any).downcast_ref::<Self>().is_some_and(|n| n.id == self.id)
    }
}
