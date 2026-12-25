use crate::{BrushDef, BrushFolder, BrushId, Geometry, ImageAsset, ImageId, Node, NodeId, NodeKind, Rgba, Style};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

/// Холст — область рисования и экспорта, в пикселях.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Canvas {
    pub width: u32,
    pub height: u32,
    /// Фон холста. В экспорт слоёв не попадает.
    pub background: Option<Rgba>,
    /// Экспорт «Рабочей области»: `true` — по холсту, `false` — по границам рисунка
    /// (как «Экспорт по холсту» в UKeyAnimate).
    #[serde(default = "export_canvas_default")]
    pub export_canvas: bool,
}

const fn export_canvas_default() -> bool {
    true
}

impl Default for Canvas {
    fn default() -> Self {
        Self { width: 512, height: 512, background: Some(Rgba::WHITE), export_canvas: true }
    }
}

/// Куда последний раз экспортировался документ: для «Обновить экспорт».
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ExportLinks {
    pub ukey: Option<PathBuf>,
    pub png_dir: Option<PathBuf>,
    /// Папка последнего экспорта картинок (рабочая область, объекты).
    #[serde(default)]
    pub image_dir: Option<PathBuf>,
}

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum DocumentError {
    #[error("узел {0} не найден")]
    MissingNode(NodeId),
    #[error("узел {0} не может содержать другие узлы")]
    NotAContainer(NodeId),
    #[error("нарушена связь родитель/потомок у узла {0}")]
    BrokenLink(NodeId),
    #[error("узел {0} не принадлежит дереву")]
    Orphan(NodeId),
    #[error("{0} не найдена")]
    MissingBrush(BrushId),
    #[error("узел {0} не фигура")]
    NotAShape(NodeId),
    #[error("{0} не найдена")]
    MissingImage(ImageId),
    #[error("узел {0} не слой и не папка: эффекты к нему не применяются")]
    NotALayer(NodeId),
}

/// Поддерево, вынутое из документа; возвращается на то же место через
/// [`Document::attach_subtree`] с теми же ключами.
#[derive(Clone, Debug)]
pub struct RemovedSubtree {
    pub(crate) root: NodeId,
    pub(crate) parent: Option<NodeId>,
    pub(crate) index: usize,
    pub(crate) nodes: Vec<(NodeId, Node)>,
}

impl RemovedSubtree {
    #[must_use]
    pub const fn root(&self) -> NodeId {
        self.root
    }
}

/// Направляющие в координатах документа.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Guides {
    /// Вертикальные линии: координата X.
    pub vertical: Vec<f64>,
    /// Горизонтальные линии: координата Y.
    pub horizontal: Vec<f64>,
}

impl Guides {
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.vertical.is_empty() && self.horizontal.is_empty()
    }
}

static REVISION: AtomicU64 = AtomicU64::new(1);

fn next_revision() -> u64 {
    REVISION.fetch_add(1, Ordering::Relaxed)
}

/// Документ: плоское хранилище узлов и порядок слоёв верхнего уровня.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Document {
    pub canvas: Canvas,
    nodes: BTreeMap<NodeId, Node>,
    /// Слои верхнего уровня снизу вверх.
    root_layers: Vec<NodeId>,
    next_id: u64,
    /// Кисти документа (общий счётчик ключей с узлами).
    #[serde(default)]
    brushes: BTreeMap<BrushId, BrushDef>,
    /// Папки списка кистей; кисти вне папок идут после них.
    #[serde(default)]
    brush_folders: Vec<BrushFolder>,
    /// Картинки для текстур, текстурных кистей и референсов (общий счётчик ключей).
    #[serde(default)]
    images: BTreeMap<ImageId, ImageAsset>,
    #[serde(default)]
    pub export: ExportLinks,
    /// Направляющие: вспомогательные линии вида, в рисунок и экспорт не попадают.
    #[serde(default)]
    pub guides: Guides,
    /// Глобально уникальная ревизия: ключ кэшей рендера. Меняется при любой правке.
    #[serde(skip, default = "next_revision")]
    revision: u64,
}

impl Default for Document {
    fn default() -> Self {
        Self::new(Canvas::default())
    }
}

impl Document {
    /// Пустой документ с одним слоем.
    #[must_use]
    pub fn new(canvas: Canvas) -> Self {
        Self::with_defaults(canvas, "Слой 1", BrushDef::defaults())
    }

    /// Пустой документ с заданными именем первого слоя и кистями
    /// (приложение передаёт их на языке интерфейса).
    #[must_use]
    pub fn with_defaults(canvas: Canvas, layer_name: &str, brushes: Vec<BrushDef>) -> Self {
        let mut doc = Self {
            canvas,
            nodes: BTreeMap::new(),
            root_layers: Vec::new(),
            next_id: 1,
            brushes: BTreeMap::new(),
            brush_folders: Vec::new(),
            images: BTreeMap::new(),
            export: ExportLinks::default(),
            guides: Guides::default(),
            revision: next_revision(),
        };
        doc.insert_node(Node::layer(layer_name), None, None).expect("вставка слоя в корень не может упасть");
        for brush in brushes {
            doc.insert_brush(brush);
        }
        doc
    }

    #[must_use]
    pub const fn revision(&self) -> u64 {
        self.revision
    }

    pub(crate) fn touch(&mut self) {
        self.revision = next_revision();
    }

    #[must_use]
    pub fn node(&self, id: NodeId) -> Option<&Node> {
        self.nodes.get(&id)
    }

    pub(crate) fn node_mut(&mut self, id: NodeId) -> Result<&mut Node, DocumentError> {
        self.nodes.get_mut(&id).ok_or(DocumentError::MissingNode(id))
    }

    /// Геометрия и стиль фигуры.
    #[must_use]
    pub fn shape(&self, id: NodeId) -> Option<(&Geometry, &Style)> {
        match &self.nodes.get(&id)?.kind {
            NodeKind::Shape { geometry, style } => Some((geometry, style)),
            NodeKind::Layer { .. } | NodeKind::Group { .. } => None,
        }
    }

    pub(crate) fn shape_mut(&mut self, id: NodeId) -> Result<(&mut Geometry, &mut Style), DocumentError> {
        match &mut self.node_mut(id)?.kind {
            NodeKind::Shape { geometry, style } => Ok((geometry, style)),
            NodeKind::Layer { .. } | NodeKind::Group { .. } => Err(DocumentError::NotAShape(id)),
        }
    }

    /// Все фигуры поддерева (узел сам может быть фигурой).
    #[must_use]
    pub fn shapes_in(&self, root: NodeId) -> Vec<NodeId> {
        let mut out = Vec::new();
        self.visit_shapes(root, &mut |id, _| out.push(id));
        out
    }

    /// Узел и все его предки видимы и не заблокированы.
    #[must_use]
    pub fn is_editable(&self, id: NodeId) -> bool {
        self.nodes.contains_key(&id) && self.blocker(id).is_none()
    }

    /// Узел и его предки, от него вверх.
    pub fn with_ancestors(&self, id: NodeId) -> impl Iterator<Item = (NodeId, &Node)> {
        let get = |id: NodeId| self.nodes.get(&id).map(|node| (id, node));
        std::iter::successors(get(id), move |(_, node)| node.parent.and_then(get))
    }

    /// Из-за чего узел нельзя править: он сам или ближайший предок скрыт или заблокирован.
    #[must_use]
    pub fn blocker(&self, id: NodeId) -> Option<&Node> {
        self.with_ancestors(id).map(|(_, node)| node).find(|n| !n.visible || n.locked)
    }

    /// Заблокирован ли узел сам или через папку.
    #[must_use]
    pub fn is_locked(&self, id: NodeId) -> bool {
        self.with_ancestors(id).any(|(_, node)| node.locked)
    }

    /// Видим ли узел вместе со всеми папками, в которых лежит.
    #[must_use]
    pub fn is_shown(&self, id: NodeId) -> bool {
        self.with_ancestors(id).all(|(_, node)| node.visible)
    }

    /// Показать или скрыть узел. Вне истории: Ctrl+Z не должен прятать слои,
    /// а отмена переименования — возвращать старую видимость.
    pub fn set_visible(&mut self, id: NodeId, visible: bool) -> Result<(), DocumentError> {
        self.node_mut(id)?.visible = visible;
        self.touch();
        Ok(())
    }

    /// Заблокировать или разблокировать узел (вне истории, как видимость).
    pub fn set_locked(&mut self, id: NodeId, locked: bool) -> Result<(), DocumentError> {
        self.node_mut(id)?.locked = locked;
        self.touch();
        Ok(())
    }

    /// Снять блокировку так, чтобы узел стал доступен: и с него, и с папок над ним.
    pub fn unlock(&mut self, id: NodeId) -> Result<(), DocumentError> {
        let locked: Vec<NodeId> = self.with_ancestors(id).filter(|(_, n)| n.locked).map(|(id, _)| id).collect();
        locked.into_iter().try_for_each(|id| self.set_locked(id, false))
    }

    #[must_use]
    pub fn brush(&self, id: BrushId) -> Option<&BrushDef> {
        self.brushes.get(&id)
    }

    pub fn brushes(&self) -> impl Iterator<Item = (BrushId, &BrushDef)> {
        self.brushes.iter().map(|(&id, b)| (id, b))
    }

    #[must_use]
    pub fn brush_folders(&self) -> &[BrushFolder] {
        &self.brush_folders
    }

    /// Номер папки, в которой лежит кисть.
    #[must_use]
    pub fn folder_of_brush(&self, id: BrushId) -> Option<usize> {
        self.brush_folders.iter().position(|f| f.brushes.contains(&id))
    }

    /// Раскрыта ли папка — вид списка, а не правка: в историю не попадает и ревизию не меняет.
    pub fn set_brush_folder_open(&mut self, index: usize, open: bool) {
        if let Some(folder) = self.brush_folders.get_mut(index) {
            folder.open = open;
        }
    }

    pub(crate) const fn brush_folders_mut(&mut self) -> &mut Vec<BrushFolder> {
        &mut self.brush_folders
    }

    pub(crate) fn insert_brush(&mut self, brush: BrushDef) -> BrushId {
        let id = BrushId::from_raw(self.next_id);
        self.next_id += 1;
        self.brushes.insert(id, brush);
        self.touch();
        id
    }

    pub(crate) fn restore_brush(&mut self, id: BrushId, brush: BrushDef) {
        self.brushes.insert(id, brush);
        self.touch();
    }

    pub(crate) fn take_brush(&mut self, id: BrushId) -> Result<BrushDef, DocumentError> {
        let brush = self.brushes.remove(&id).ok_or(DocumentError::MissingBrush(id))?;
        self.touch();
        Ok(brush)
    }

    pub(crate) fn brush_mut(&mut self, id: BrushId) -> Result<&mut BrushDef, DocumentError> {
        self.brushes.get_mut(&id).ok_or(DocumentError::MissingBrush(id))
    }

    /// Добавляет кисть вне истории. Кисти документа — запас, как и картинки: на них ссылаются
    /// фигуры, а лишние не сохраняются; список, который правит пользователь, — в библиотеке.
    pub fn add_brush(&mut self, brush: BrushDef) -> BrushId {
        self.insert_brush(brush)
    }

    /// Обновляет кисть документа вслед за библиотекой (вне истории: отменяет её библиотека).
    pub fn sync_brush(&mut self, id: BrushId, brush: BrushDef) {
        if let Some(slot) = self.brushes.get_mut(&id)
            && *slot != brush
        {
            *slot = brush;
            self.touch();
        }
    }

    /// Кисти, которыми обведены фигуры.
    #[must_use]
    pub fn used_brushes(&self) -> BTreeSet<BrushId> {
        self.nodes
            .values()
            .filter_map(|n| match &n.kind {
                NodeKind::Shape { style, .. } => style.brush(),
                NodeKind::Layer { .. } | NodeKind::Group { .. } => None,
            })
            .collect()
    }

    /// Добавляет картинку. Это хранилище, а не правка рисунка, поэтому оно вне
    /// истории: картинку используют следующие команды, а лишние не сохраняются.
    pub fn add_image(&mut self, asset: ImageAsset) -> ImageId {
        let id = ImageId::from_raw(self.next_id);
        self.next_id += 1;
        self.images.insert(id, asset);
        self.touch();
        id
    }

    #[must_use]
    pub fn image(&self, id: ImageId) -> Option<&ImageAsset> {
        self.images.get(&id)
    }

    /// Для загрузчика: декодированные пиксели после чтения файла.
    pub fn image_mut(&mut self, id: ImageId) -> Option<&mut ImageAsset> {
        self.touch();
        self.images.get_mut(&id)
    }

    pub fn images(&self) -> impl Iterator<Item = (ImageId, &ImageAsset)> {
        self.images.iter().map(|(&id, a)| (id, a))
    }

    /// Картинки, на которые ссылаются фигуры и кисти.
    #[must_use]
    pub fn used_images(&self) -> BTreeSet<ImageId> {
        let shapes = self.nodes.values().filter_map(|n| match &n.kind {
            NodeKind::Shape { style, .. } => Some(style.images()),
            NodeKind::Layer { .. } | NodeKind::Group { .. } => None,
        });
        shapes.flatten().chain(self.brushes.values().filter_map(|b| b.kind.image())).collect()
    }

    /// Копия без кистей и картинок, на которые никто не ссылается (для сохранения). Кисти
    /// старых файлов (`uid` 0) остаются: в библиотеке их может не быть.
    #[must_use]
    pub fn without_unused(&self) -> Self {
        let mut doc = self.clone();
        let used = doc.used_brushes();
        doc.brushes.retain(|id, b| b.uid == 0 || used.contains(id));
        doc.brush_folders.retain(|f| f.brushes.iter().any(|b| doc.brushes.contains_key(b)));
        doc.without_unused_images()
    }

    /// Копия без картинок, на которые никто не ссылается.
    #[must_use]
    pub fn without_unused_images(&self) -> Self {
        let used = self.used_images();
        let mut doc = self.clone();
        doc.images.retain(|id, _| used.contains(id));
        doc
    }

    /// Слои верхнего уровня снизу вверх.
    #[must_use]
    pub fn layers(&self) -> &[NodeId] {
        &self.root_layers
    }

    /// Дети узла (или слои верхнего уровня для `None`).
    #[must_use]
    pub fn children_of(&self, parent: Option<NodeId>) -> &[NodeId] {
        match parent {
            None => &self.root_layers,
            Some(id) => self.nodes.get(&id).map_or(&[], Node::children),
        }
    }

    /// Дети узла в порядке отрисовки, снизу вверх: слои, вложенные в слой, лежат над его фигурами.
    #[must_use]
    pub fn paint_children(&self, parent: Option<NodeId>) -> Vec<NodeId> {
        let children = self.children_of(parent).iter().copied();
        let (mut out, layers): (Vec<_>, Vec<_>) =
            children.partition(|c| self.nodes.get(c).is_some_and(Node::is_object));
        out.extend(layers);
        out
    }

    /// Вложены ли в узел слои: у папки и маски — всегда можно вложить, даже если пока пусто.
    #[must_use]
    pub fn holds_layers(&self, id: NodeId) -> bool {
        self.nodes.get(&id).is_some_and(|n| {
            n.is_folder()
                || n.is_mask()
                || (n.is_layer() && n.children().iter().any(|c| self.nodes.get(c).is_some_and(Node::is_layer)))
        })
    }

    /// Слои-маски, которые обрезают узел: он лежит в слое, вложенном в маску.
    pub fn masks_over(&self, id: NodeId) -> impl Iterator<Item = NodeId> {
        self.with_ancestors(id)
            .filter(|(_, n)| n.is_layer())
            .filter_map(|(_, n)| n.parent.filter(|p| self.nodes.get(p).is_some_and(Node::is_mask)))
    }

    /// Уникальное имя вида `«{base} N»` среди слоёв и папок.
    #[must_use]
    pub fn unique_layer_name(&self, base: &str) -> String {
        self.unique_layer_names(base, 1).pop().expect("бесконечный итератор")
    }

    /// `count` свободных имён `«{base} N»` по возрастанию N.
    #[must_use]
    pub fn unique_layer_names(&self, base: &str, count: usize) -> Vec<String> {
        (1..)
            .map(|n| format!("{base} {n}"))
            .filter(|name| !self.nodes.values().any(|n| n.is_layer() && n.name == *name))
            .take(count)
            .collect()
    }

    /// Родитель узла и его место среди соседей.
    #[must_use]
    pub fn position_of(&self, id: NodeId) -> Option<(Option<NodeId>, usize)> {
        let parent = self.nodes.get(&id)?.parent;
        let index = self.children_of(parent).iter().position(|&s| s == id)?;
        Some((parent, index))
    }

    /// Лежит ли `id` внутри `ancestor` (или совпадает с ним).
    #[must_use]
    pub fn is_inside(&self, mut id: NodeId, ancestor: NodeId) -> bool {
        loop {
            if id == ancestor {
                return true;
            }
            match self.nodes.get(&id).and_then(|n| n.parent) {
                Some(parent) => id = parent,
                None => return false,
            }
        }
    }

    /// Слой (не папка), которому принадлежит узел.
    #[must_use]
    pub fn layer_of(&self, mut id: NodeId) -> Option<NodeId> {
        loop {
            let node = self.nodes.get(&id)?;
            if node.is_layer() && !node.is_folder() {
                return Some(id);
            }
            id = node.parent?;
        }
    }

    /// Слои с фигурами (без папок) снизу вверх, с учётом вложенности в папки и слои.
    #[must_use]
    pub fn drawing_layers(&self) -> Vec<NodeId> {
        fn walk(doc: &Document, ids: &[NodeId], out: &mut Vec<NodeId>) {
            for &id in ids {
                match doc.nodes.get(&id) {
                    Some(n) if n.is_folder() => walk(doc, n.children(), out),
                    Some(n) if n.is_layer() => {
                        out.push(id);
                        walk(doc, n.children(), out);
                    }
                    _ => {}
                }
            }
        }
        let mut out = Vec::new();
        walk(self, &self.root_layers, &mut out);
        out
    }

    /// Слои, которые уходят в экспорт: [`Self::drawing_layers`] без референсов
    /// и без слоёв внутри папок-референсов.
    #[must_use]
    pub fn export_layers(&self) -> Vec<NodeId> {
        let in_reference = |mut id: NodeId| loop {
            match self.nodes.get(&id) {
                Some(n) if n.is_reference() => return true,
                Some(Node { parent: Some(p), .. }) => id = *p,
                _ => return false,
            }
        };
        self.drawing_layers().into_iter().filter(|&id| !in_reference(id)).collect()
    }

    /// Видимость и прозрачность слоя с учётом папок, в которых он лежит.
    #[must_use]
    pub fn effective_visibility(&self, id: NodeId) -> (bool, f32) {
        let mut visible = true;
        let mut opacity = 1.0;
        let mut cur = Some(id);
        while let Some(node) = cur.and_then(|c| self.nodes.get(&c)) {
            visible &= node.visible;
            opacity *= node.opacity;
            cur = node.parent;
        }
        (visible, opacity)
    }

    /// Переносит узел к другому родителю; возвращает прежние родителя и место.
    pub(crate) fn reparent(
        &mut self,
        id: NodeId,
        parent: Option<NodeId>,
        index: usize,
    ) -> Result<(Option<NodeId>, usize), DocumentError> {
        if parent.is_some_and(|p| self.is_inside(p, id)) {
            return Err(DocumentError::BrokenLink(id));
        }
        let old_parent = self.nodes.get(&id).ok_or(DocumentError::MissingNode(id))?.parent;
        // Сначала проверяем, что новый родитель — контейнер: ошибка не должна оставить узел вынутым.
        self.siblings_mut(parent)?;
        let siblings = self.siblings_mut(old_parent)?;
        let old_index = siblings.iter().position(|&s| s == id).ok_or(DocumentError::BrokenLink(id))?;
        siblings.remove(old_index);
        let siblings = self.siblings_mut(parent)?;
        let index = index.min(siblings.len());
        siblings.insert(index, id);
        self.node_mut(id)?.parent = parent;
        self.touch();
        Ok((old_parent, old_index))
    }

    fn siblings_mut(&mut self, parent: Option<NodeId>) -> Result<&mut Vec<NodeId>, DocumentError> {
        match parent {
            None => Ok(&mut self.root_layers),
            Some(id) => self.node_mut(id)?.children_mut().ok_or(DocumentError::NotAContainer(id)),
        }
    }

    /// Вставляет узел; `index = None` — в конец (наверх).
    pub(crate) fn insert_node(
        &mut self,
        mut node: Node,
        parent: Option<NodeId>,
        index: Option<usize>,
    ) -> Result<NodeId, DocumentError> {
        let id = NodeId::from_raw(self.next_id);
        let siblings = self.siblings_mut(parent)?;
        let index = index.unwrap_or(siblings.len()).min(siblings.len());
        siblings.insert(index, id);
        self.next_id += 1;
        node.parent = parent;
        self.nodes.insert(id, node);
        self.touch();
        Ok(id)
    }

    /// Вынимает узел вместе с потомками.
    pub(crate) fn detach_subtree(&mut self, root: NodeId) -> Result<RemovedSubtree, DocumentError> {
        let parent = self.nodes.get(&root).ok_or(DocumentError::MissingNode(root))?.parent;
        let siblings = self.siblings_mut(parent)?;
        let index = siblings.iter().position(|&s| s == root).ok_or(DocumentError::BrokenLink(root))?;
        siblings.remove(index);

        let mut nodes = Vec::new();
        let mut stack = vec![root];
        while let Some(id) = stack.pop() {
            let node = self.nodes.remove(&id).ok_or(DocumentError::MissingNode(id))?;
            stack.extend_from_slice(node.children());
            nodes.push((id, node));
        }
        self.touch();
        Ok(RemovedSubtree { root, parent, index, nodes })
    }

    /// Возвращает вынутое поддерево на прежнее место с прежними ключами.
    pub(crate) fn attach_subtree(&mut self, subtree: RemovedSubtree) -> Result<(), DocumentError> {
        let RemovedSubtree { root, parent, index, nodes } = subtree;
        let siblings = self.siblings_mut(parent)?;
        let index = index.min(siblings.len());
        siblings.insert(index, root);
        self.nodes.extend(nodes);
        self.touch();
        Ok(())
    }

    /// Переставляет узел среди соседей; возвращает прежний индекс.
    pub(crate) fn move_node(&mut self, id: NodeId, to: usize) -> Result<usize, DocumentError> {
        let parent = self.nodes.get(&id).ok_or(DocumentError::MissingNode(id))?.parent;
        let siblings = self.siblings_mut(parent)?;
        let from = siblings.iter().position(|&s| s == id).ok_or(DocumentError::BrokenLink(id))?;
        let to = to.min(siblings.len() - 1);
        let moved = siblings.remove(from);
        siblings.insert(to, moved);
        self.touch();
        Ok(from)
    }

    /// Задаёт новый порядок детей (те же узлы); возвращает прежний.
    pub(crate) fn set_order(
        &mut self,
        parent: Option<NodeId>,
        order: Vec<NodeId>,
    ) -> Result<Vec<NodeId>, DocumentError> {
        let siblings = self.siblings_mut(parent)?;
        let mut a = siblings.clone();
        let mut b = order.clone();
        a.sort_unstable();
        b.sort_unstable();
        if a != b {
            return Err(DocumentError::BrokenLink(parent.unwrap_or_else(|| NodeId::from_raw(0))));
        }
        let old = std::mem::replace(siblings, order);
        self.touch();
        Ok(old)
    }

    /// Углы объектов из файла старой версии, где они не записаны: по форме фигуры.
    pub fn restore_angles(&mut self) {
        for node in self.nodes.values_mut().filter(|n| n.angle.is_none()) {
            let guess = if let NodeKind::Shape { geometry, .. } = &node.kind { geometry.guess_angle() } else { 0.0 };
            node.angle = Some(guess);
        }
    }

    /// Проверка целостности дерева после загрузки файла.
    pub fn validate(&self) -> Result<(), DocumentError> {
        let mut reachable = 0usize;
        let mut stack: Vec<(Option<NodeId>, NodeId)> = self.root_layers.iter().map(|&id| (None, id)).collect();
        while let Some((parent, id)) = stack.pop() {
            let node = self.nodes.get(&id).ok_or(DocumentError::MissingNode(id))?;
            if node.parent != parent {
                return Err(DocumentError::BrokenLink(id));
            }
            // В корне и в папках лежат только слои и папки.
            let parent_is_folder = parent.and_then(|p| self.nodes.get(&p)).is_some_and(Node::is_folder);
            if (parent.is_none() || parent_is_folder) && !node.is_layer() {
                return Err(DocumentError::NotAContainer(id));
            }
            // В группе лежат только фигуры и группы.
            let parent_is_group = parent.and_then(|p| self.nodes.get(&p)).is_some_and(Node::is_group);
            if parent_is_group && node.is_layer() {
                return Err(DocumentError::NotAContainer(id));
            }
            if id.raw() >= self.next_id
                || self.brushes.keys().any(|b| b.raw() == id.raw())
                || self.images.keys().any(|i| i.raw() == id.raw())
            {
                return Err(DocumentError::BrokenLink(id));
            }
            reachable += 1;
            stack.extend(node.children().iter().map(|&c| (Some(id), c)));
        }
        if let Some(b) = self.brushes.keys().find(|b| b.raw() >= self.next_id) {
            return Err(DocumentError::MissingBrush(*b));
        }
        if let Some(i) = self.images.keys().find(|i| i.raw() >= self.next_id) {
            return Err(DocumentError::MissingImage(*i));
        }
        if reachable != self.nodes.len() {
            let orphan =
                self.nodes.keys().copied().find(|id| !self.is_reachable(*id)).unwrap_or_else(|| NodeId::from_raw(0));
            return Err(DocumentError::Orphan(orphan));
        }
        Ok(())
    }

    fn is_reachable(&self, mut id: NodeId) -> bool {
        loop {
            match self.nodes.get(&id).and_then(|n| n.parent) {
                Some(parent) => id = parent,
                None => return self.root_layers.contains(&id),
            }
        }
    }

    /// Обход фигур слоя в порядке отрисовки (снизу вверх), с учётом вложенности.
    pub fn visit_shapes(&self, root: NodeId, f: &mut impl FnMut(NodeId, &Node)) {
        let Some(node) = self.nodes.get(&root) else {
            return;
        };
        match node.kind {
            NodeKind::Shape { .. } => f(root, node),
            NodeKind::Layer { .. } | NodeKind::Group { .. } => {
                for child in self.paint_children(Some(root)) {
                    self.visit_shapes(child, f);
                }
            }
        }
    }

    /// Фигуры всех узлов списка (группы и слои раскрываются) без повторов,
    /// в порядке списка.
    #[must_use]
    pub fn expand_shapes(&self, ids: &[NodeId]) -> Vec<NodeId> {
        let mut out = Vec::new();
        let mut seen = BTreeSet::new();
        for &id in ids {
            self.visit_shapes(id, &mut |shape, _| {
                if seen.insert(shape) {
                    out.push(shape);
                }
            });
        }
        out
    }

    /// Объект холста, которым выделяется узел: самая внешняя группа над ним
    /// внутри `scope` (группы, в которую вошли двойным щелчком) или сам узел.
    #[must_use]
    pub fn object_of(&self, mut id: NodeId, scope: Option<NodeId>) -> NodeId {
        while let Some(parent) = self.nodes.get(&id).and_then(|n| n.parent) {
            let is_group = self.nodes.get(&parent).is_some_and(Node::is_group);
            if !is_group || Some(parent) == scope {
                break;
            }
            id = parent;
        }
        id
    }

    /// Объекты верхнего уровня (фигуры и группы) слоя и всех слоёв, вложенных в него или в папку,
    /// снизу вверх.
    #[must_use]
    pub fn objects_in(&self, id: NodeId) -> Vec<NodeId> {
        let Some(node) = self.nodes.get(&id) else { return Vec::new() };
        match &node.kind {
            NodeKind::Layer { .. } => {
                self.paint_children(Some(id)).into_iter().flat_map(|child| self.objects_in(child)).collect()
            }
            NodeKind::Shape { .. } | NodeKind::Group { .. } => vec![id],
        }
    }

    /// Копия поддерева узла для буфера обмена и дублирования.
    #[must_use]
    pub fn tree(&self, id: NodeId) -> Option<NodeTree> {
        let node = self.nodes.get(&id)?;
        let children = node.children().iter().filter_map(|&c| self.tree(c)).collect();
        let mut node = node.clone();
        node.parent = None;
        if let Some(list) = node.children_mut() {
            list.clear();
        }
        Some(NodeTree { node, children })
    }

    /// Вставляет поддерево с новыми ключами; возвращает ключ корня.
    pub(crate) fn insert_tree(
        &mut self,
        tree: NodeTree,
        parent: Option<NodeId>,
        index: Option<usize>,
    ) -> Result<NodeId, DocumentError> {
        let NodeTree { mut node, children } = tree;
        if let Some(list) = node.children_mut() {
            list.clear();
        }
        let id = self.insert_node(node, parent, index)?;
        for child in children {
            self.insert_tree(child, Some(id), None)?;
        }
        Ok(id)
    }
}

/// Узел вместе с потомками, без ключей: копия для вставки в любой документ.
#[derive(Clone, Debug, PartialEq)]
pub struct NodeTree {
    /// Узел с пустым списком детей.
    pub node: Node,
    pub children: Vec<NodeTree>,
}

impl NodeTree {
    #[must_use]
    pub const fn leaf(node: Node) -> Self {
        Self { node, children: Vec::new() }
    }

    /// Все узлы дерева в прямом порядке (для правки стилей при переносе).
    pub fn nodes_mut(&mut self) -> Vec<&mut Node> {
        let mut out = vec![&mut self.node];
        for child in &mut self.children {
            out.extend(child.nodes_mut());
        }
        out
    }

    /// Все узлы дерева в прямом порядке.
    #[must_use]
    pub fn nodes(&self) -> Vec<&Node> {
        let mut out = vec![&self.node];
        for child in &self.children {
            out.extend(child.nodes());
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn new_document_is_valid() {
        let doc = Document::default();
        assert_eq!(doc.layers().len(), 1);
        doc.validate().unwrap();
    }

    #[test]
    fn detach_and_attach_keep_ids() {
        let mut doc = Document::default();
        let layer = doc.layers()[0];
        let a = doc.insert_node(Node::layer("вложенный"), Some(layer), None).unwrap();
        let sub = doc.detach_subtree(layer).unwrap();
        assert!(doc.node(a).is_none());
        doc.attach_subtree(sub).unwrap();
        assert_eq!(doc.node(a).unwrap().parent, Some(layer));
        doc.validate().unwrap();
    }

    #[test]
    fn hidden_folder_hides_its_layers() {
        let mut doc = Document::default();
        let folder = doc.insert_node(Node::folder("папка"), None, None).unwrap();
        let layer = doc.insert_node(Node::layer("слой"), Some(folder), None).unwrap();
        assert!(doc.is_shown(layer));
        doc.set_visible(folder, false).unwrap();
        assert!(doc.node(layer).unwrap().visible && !doc.is_shown(layer));
    }

    #[test]
    fn revision_changes_on_edit() {
        let mut doc = Document::default();
        let before = doc.revision();
        doc.insert_node(Node::layer("x"), None, None).unwrap();
        assert_ne!(before, doc.revision());
    }

    #[test]
    fn reparent_into_folder_and_back() {
        let mut doc = Document::default();
        let layer = doc.layers()[0];
        let folder = doc.insert_node(Node::folder("Папка"), None, None).unwrap();
        let (old_parent, old_index) = doc.reparent(layer, Some(folder), 0).unwrap();
        assert_eq!(doc.layers(), &[folder]);
        assert_eq!(doc.drawing_layers(), vec![layer]);
        doc.validate().unwrap();
        assert!(doc.reparent(folder, Some(folder), 0).is_err(), "папку нельзя положить в саму себя");
        doc.reparent(layer, old_parent, old_index).unwrap();
        assert_eq!(doc.layers(), &[layer, folder]);
        doc.validate().unwrap();
    }

    #[test]
    fn reference_layers_are_not_exported() {
        let mut doc = Document::default();
        let layer = doc.layers()[0];
        let reference = doc.insert_node(Node::reference("Референс"), None, None).unwrap();
        assert_eq!(doc.drawing_layers(), vec![layer, reference]);
        assert_eq!(doc.export_layers(), vec![layer]);
    }

    #[test]
    fn unused_library_brushes_are_dropped_on_save_copy() {
        let mut doc = Document::default();
        let legacy = doc.brushes().next().unwrap().0;
        let copy = doc.add_brush(BrushDef { uid: 7, ..BrushDef::new("к", crate::BrushKind::default_profile()) });
        let saved = doc.without_unused();
        assert!(saved.brush(legacy).is_some() && saved.brush(copy).is_none());
        let style = crate::Style {
            stroke: Some(crate::StrokeStyle { brush: Some(copy), ..crate::StrokeStyle::default() }),
            ..crate::Style::default()
        };
        let rect = crate::Geometry::Primitive(crate::Primitive::rect(kurbo::Rect::new(0.0, 0.0, 1.0, 1.0)));
        doc.insert_node(Node::shape("s", rect, style), Some(doc.layers()[0]), None).unwrap();
        assert!(doc.without_unused().brush(copy).is_some());
    }

    #[test]
    fn unused_images_are_dropped_on_save_copy() {
        let mut doc = Document::default();
        let px = crate::Pixels::new(1, 1, vec![0, 0, 0, 255]).unwrap();
        let id = doc.add_image(ImageAsset::new("a", "png", std::sync::Arc::from(&b""[..]), px));
        assert!(doc.image(id).is_some());
        doc.validate().unwrap();
        assert!(doc.without_unused_images().image(id).is_none());
    }

    #[test]
    fn groups_and_trees() {
        use crate::command::AddNode;
        use crate::{Command, Geometry, Primitive, Style};
        let rect = || {
            let r = kurbo::Rect::new(0.0, 0.0, 1.0, 1.0);
            Node::shape("s", Geometry::Primitive(Primitive::rect(r)), Style::default())
        };
        let mut doc = Document::default();
        let layer = doc.layers()[0];
        let group = doc.insert_node(Node::group("g"), Some(layer), None).unwrap();
        let inner = doc.insert_node(Node::group("g2"), Some(group), None).unwrap();
        let a = doc.insert_node(rect(), Some(inner), None).unwrap();
        let b = doc.insert_node(rect(), Some(group), None).unwrap();
        doc.validate().unwrap();
        assert_eq!(doc.object_of(a, None), group);
        assert_eq!(doc.object_of(a, Some(group)), inner);
        assert_eq!(doc.object_of(b, Some(group)), b);
        assert_eq!(doc.expand_shapes(&[group, a]), vec![a, b]);
        assert_eq!(doc.objects_in(layer), vec![group]);

        // Копия группы вставляется целиком с новыми ключами; отмена и повтор сохраняют их.
        let tree = doc.tree(group).unwrap();
        assert_eq!(tree.nodes().len(), 4);
        let mut add = AddNode::tree("", tree, Some(layer), None);
        add.apply(&mut doc).unwrap();
        let copy = add.created().unwrap();
        let copied = doc.shapes_in(copy);
        assert_eq!(copied.len(), 2);
        assert!(!copied.contains(&a));
        add.revert(&mut doc).unwrap();
        assert!(doc.node(copy).is_none());
        add.apply(&mut doc).unwrap();
        assert_eq!(doc.shapes_in(copy), copied);
        doc.validate().unwrap();

        // Слой внутри группы — повреждённый файл.
        doc.insert_node(Node::layer("x"), Some(group), None).unwrap();
        assert!(doc.validate().is_err());
    }

    #[test]
    fn unique_names() {
        let doc = Document::default();
        assert_eq!(doc.unique_layer_name("Слой"), "Слой 2");
    }
}
