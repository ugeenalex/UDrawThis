use crate::{BlendMode, Effect, Geometry, NodeId, Pose, Style};
use serde::{Deserialize, Serialize};

/// Узел дерева документа: слой, фигура или группа фигур.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Node {
    pub name: String,
    pub parent: Option<NodeId>,
    pub visible: bool,
    pub locked: bool,
    /// Непрозрачность 0..=1.
    pub opacity: f32,
    pub blend: BlendMode,
    /// Поворот объекта, градусы (см. [`Pose`]).
    /// `None` — файл старой версии: угол восстанавливает [`crate::Document::restore_angles`].
    #[serde(default)]
    pub(crate) angle: Option<f64>,
    /// Наклон объекта, градусы.
    #[serde(default)]
    pub(crate) skew: f64,
    pub kind: NodeKind,
}

// Фигура крупнее слоя из-за текстурных красок, но слоёв единицы — упаковка в Box не окупится.
#[allow(clippy::large_enum_variant)]
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum NodeKind {
    /// Слой с фигурами или папка (`folder`) со слоями. Слой экспортируется
    /// в UKeyAnimate отдельной частью, папка только объединяет слои. В слой тоже можно
    /// вложить слои — так работает маска; они рисуются над его фигурами.
    Layer {
        children: Vec<NodeId>,
        #[serde(default)]
        folder: bool,
        /// Референс: картинка-подложка для обрисовки, в экспорт не попадает.
        #[serde(default)]
        reference: bool,
        /// Эффекты: действуют на всё содержимое слоя или папки.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        effects: Vec<Effect>,
        /// Маска: фигуры слоя не рисуются, а обрезают вложенные в него слои.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        mask: bool,
    },
    Shape {
        geometry: Geometry,
        style: Style,
    },
    /// Группа объектов внутри слоя: фигуры склеены, но не слиты. Двигается,
    /// масштабируется и оформляется как один объект; в экспорт уходит в составе слоя.
    Group {
        children: Vec<NodeId>,
    },
}

impl Node {
    #[must_use]
    pub fn layer(name: impl Into<String>) -> Self {
        Self::with_kind(
            name,
            NodeKind::Layer { children: Vec::new(), folder: false, reference: false, effects: Vec::new(), mask: false },
        )
    }

    /// Папка слоёв.
    #[must_use]
    pub fn folder(name: impl Into<String>) -> Self {
        Self::with_kind(
            name,
            NodeKind::Layer { children: Vec::new(), folder: true, reference: false, effects: Vec::new(), mask: false },
        )
    }

    /// Слой-референс: полупрозрачный и без экспорта.
    #[must_use]
    pub fn reference(name: impl Into<String>) -> Self {
        Self {
            opacity: 0.5,
            ..Self::with_kind(
                name,
                NodeKind::Layer {
                    children: Vec::new(),
                    folder: false,
                    reference: true,
                    effects: Vec::new(),
                    mask: false,
                },
            )
        }
    }

    /// Группа объектов.
    #[must_use]
    pub fn group(name: impl Into<String>) -> Self {
        Self::with_kind(name, NodeKind::Group { children: Vec::new() })
    }

    #[must_use]
    pub fn shape(name: impl Into<String>, geometry: Geometry, style: Style) -> Self {
        Self::with_kind(name, NodeKind::Shape { geometry, style })
    }

    fn with_kind(name: impl Into<String>, kind: NodeKind) -> Self {
        Self {
            name: name.into(),
            parent: None,
            visible: true,
            locked: false,
            opacity: 1.0,
            blend: BlendMode::Normal,
            angle: Some(0.0),
            skew: 0.0,
            kind,
        }
    }

    /// Поворот и наклон объекта: сколько набралось всеми способами.
    #[must_use]
    pub fn pose(&self) -> Pose {
        Pose { angle: self.angle.unwrap_or(0.0), skew: self.skew }
    }

    #[must_use]
    pub const fn with_pose(mut self, pose: Pose) -> Self {
        self.set_pose(pose);
        self
    }

    #[must_use]
    pub const fn with_opacity(mut self, opacity: f32) -> Self {
        self.opacity = opacity.clamp(0.0, 1.0);
        self
    }

    pub(crate) const fn set_pose(&mut self, pose: Pose) {
        self.angle = Some(pose.angle);
        self.skew = pose.skew;
    }

    #[must_use]
    pub fn children(&self) -> &[NodeId] {
        match &self.kind {
            NodeKind::Layer { children, .. } | NodeKind::Group { children } => children,
            NodeKind::Shape { .. } => &[],
        }
    }

    pub(crate) fn children_mut(&mut self) -> Option<&mut Vec<NodeId>> {
        match &mut self.kind {
            NodeKind::Layer { children, .. } | NodeKind::Group { children } => Some(children),
            NodeKind::Shape { .. } => None,
        }
    }

    /// Эффекты слоя или папки; у фигур и групп их нет.
    #[must_use]
    pub fn effects(&self) -> &[Effect] {
        match &self.kind {
            NodeKind::Layer { effects, .. } => effects,
            NodeKind::Shape { .. } | NodeKind::Group { .. } => &[],
        }
    }

    pub(crate) fn effects_mut(&mut self) -> Option<&mut Vec<Effect>> {
        match &mut self.kind {
            NodeKind::Layer { effects, .. } => Some(effects),
            NodeKind::Shape { .. } | NodeKind::Group { .. } => None,
        }
    }

    #[must_use]
    pub const fn is_folder(&self) -> bool {
        matches!(self.kind, NodeKind::Layer { folder: true, .. })
    }

    #[must_use]
    pub const fn is_reference(&self) -> bool {
        matches!(self.kind, NodeKind::Layer { reference: true, .. })
    }

    #[must_use]
    pub const fn is_mask(&self) -> bool {
        matches!(self.kind, NodeKind::Layer { mask: true, .. })
    }

    /// Слой, который можно сделать маской: со своими фигурами, не папка и не референс.
    #[must_use]
    pub const fn can_mask(&self) -> bool {
        matches!(self.kind, NodeKind::Layer { folder: false, reference: false, .. })
    }

    #[must_use]
    pub const fn is_layer(&self) -> bool {
        matches!(self.kind, NodeKind::Layer { .. })
    }

    #[must_use]
    pub const fn is_group(&self) -> bool {
        matches!(self.kind, NodeKind::Group { .. })
    }

    #[must_use]
    pub const fn is_shape(&self) -> bool {
        matches!(self.kind, NodeKind::Shape { .. })
    }

    /// Объект холста: фигура или группа (то, что выделяется на холсте).
    #[must_use]
    pub const fn is_object(&self) -> bool {
        !self.is_layer()
    }

    #[must_use]
    pub fn props(&self) -> NodeProps {
        NodeProps {
            name: self.name.clone(),
            visible: self.visible,
            locked: self.locked,
            opacity: self.opacity,
            blend: self.blend,
        }
    }

    /// Видимость и блокировка здесь не меняются: это не правка рисунка и их нет
    /// в истории (как в Illustrator), см. [`crate::Document::set_visible`].
    pub(crate) fn set_props(&mut self, props: NodeProps) {
        self.name = props.name;
        self.opacity = props.opacity.clamp(0.0, 1.0);
        self.blend = props.blend;
    }
}

/// Свойства узла для панели слоёв. Команда `SetNodeProps` меняет имя,
/// непрозрачность и режим; видимость и блокировка только читаются.
#[derive(Clone, Debug, PartialEq)]
pub struct NodeProps {
    pub name: String,
    pub visible: bool,
    pub locked: bool,
    pub opacity: f32,
    pub blend: BlendMode,
}
