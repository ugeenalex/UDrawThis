//! Буферы обмена приложения: фигуры (Ctrl+C/Ctrl+V) и оформление
//! («Скопировать свойства» / «Вставить свойства»). Они общие для всех вкладок,
//! поэтому вместе с фигурами запоминаются кисти и картинки, на которые те
//! ссылаются: при вставке в другой документ они переносятся и ключи меняются.

use crate::app::UDrawApp;
use std::collections::HashMap;
use ud_model::command::{AddBrush, SetStyle};
use ud_model::kurbo::{Affine, Rect, Shape};
use ud_model::{
    BrushDef, BrushId, BrushKind, Command, Document, GroupKey, ImageAsset, ImageId, Node, NodeKind, NodeTree, Style,
};

/// Кисти и картинки документа-источника, нужные скопированному оформлению.
#[derive(Clone, Debug, Default)]
pub struct Deps {
    /// Документ, откуда скопировано (`DocState::uid`): в нём же переносить нечего.
    source: u64,
    brushes: Vec<(BrushId, BrushDef)>,
    images: Vec<(ImageId, ImageAsset)>,
}

impl Deps {
    fn collect<'a>(doc: &Document, source: u64, styles: impl IntoIterator<Item = &'a Style>) -> Self {
        let mut deps = Self { source, ..Self::default() };
        let mut images: Vec<ImageId> = Vec::new();
        for style in styles {
            images.extend(style.images());
            if let Some(id) = style.brush()
                && let Some(def) = doc.brush(id)
                && !deps.brushes.iter().any(|(b, _)| *b == id)
            {
                images.extend(def.kind.image());
                deps.brushes.push((id, def.clone()));
            }
        }
        images.sort_unstable();
        images.dedup();
        deps.images = images.into_iter().filter_map(|id| Some((id, doc.image(id)?.clone()))).collect();
        deps
    }
}

/// Скопированные объекты (группы — вместе с содержимым).
#[derive(Clone, Debug)]
pub struct NodeClip {
    pub nodes: Vec<NodeTree>,
    deps: Deps,
}

/// Скопированное оформление и рамка фигуры, с которой его сняли.
#[derive(Clone, Debug)]
pub struct StyleClip {
    style: Style,
    /// Общая непрозрачность объекта.
    opacity: f32,
    bounds: Rect,
    deps: Deps,
}

fn style_of(node: &Node) -> Option<&Style> {
    match &node.kind {
        NodeKind::Shape { style, .. } => Some(style),
        NodeKind::Layer { .. } | NodeKind::Group { .. } => None,
    }
}

impl NodeClip {
    #[must_use]
    pub fn new(doc: &Document, source: u64, nodes: Vec<NodeTree>) -> Self {
        let deps = Deps::collect(doc, source, nodes.iter().flat_map(NodeTree::nodes).filter_map(style_of));
        Self { nodes, deps }
    }
}

/// Новые ключи кистей и картинок в документе-приёмнике.
#[derive(Debug, Default)]
struct KeyMap {
    brushes: HashMap<BrushId, BrushId>,
    images: HashMap<ImageId, ImageId>,
}

impl KeyMap {
    fn style(&self, style: Style) -> Style {
        style.remapped(|b| self.brushes.get(&b).copied(), |i| self.images.get(&i).copied().unwrap_or(i))
    }
}

/// Кисть с теми же настройками, но с картинкой из документа-приёмника.
fn brush_in_target(def: &BrushDef, images: &HashMap<ImageId, ImageId>) -> BrushDef {
    let mut def = def.clone();
    if let BrushKind::Stamp { image, .. } = &mut def.kind {
        *image = images.get(image).copied().unwrap_or(*image);
    }
    def
}

impl UDrawApp {
    /// Переносит кисти и картинки источника в активный документ (одинаковые не дублируются).
    /// Кисти добавляются командами в жест `group`, чтобы вставка отменялась одним шагом.
    fn import_deps(&mut self, deps: &Deps, group: GroupKey) -> Option<KeyMap> {
        if deps.source == self.doc.uid() {
            return None;
        }
        let mut map = KeyMap::default();
        for (old, asset) in &deps.images {
            let doc = &mut self.doc.doc;
            let existing = doc.images().find(|(_, a)| a.source == asset.source).map(|(id, _)| id);
            map.images.insert(*old, existing.unwrap_or_else(|| doc.add_image(asset.clone())));
        }
        for (old, def) in &deps.brushes {
            let def = brush_in_target(def, &map.images);
            let find = |doc: &Document| doc.brushes().find(|(_, b)| **b == def).map(|(id, _)| id);
            let id = match find(&self.doc.doc) {
                Some(id) => Some(id),
                None => {
                    self.execute_all(vec![Box::new(AddBrush::new(def.clone()))], Some(group));
                    find(&self.doc.doc)
                }
            };
            if let Some(id) = id {
                map.brushes.insert(*old, id);
            }
        }
        Some(map)
    }

    /// Узлы буфера для вставки в активный документ (с перенесёнными кистями и картинками).
    pub(crate) fn clipboard_nodes(&mut self, group: GroupKey) -> Vec<NodeTree> {
        let Some(clip) = self.clipboard.clone() else { return Vec::new() };
        let Some(map) = self.import_deps(&clip.deps, group) else { return clip.nodes };
        clip.nodes
            .into_iter()
            .map(|mut tree| {
                for node in tree.nodes_mut() {
                    if let NodeKind::Shape { style, .. } = &mut node.kind {
                        *style = map.style(style.clone());
                    }
                }
                tree
            })
            .collect()
    }

    /// «Скопировать свойства»: заливка, обводка и непрозрачность первой выделенной фигуры.
    pub(crate) fn copy_style(&mut self) {
        let doc = &self.doc.doc;
        let Some((geometry, style)) =
            self.selected_shapes().into_iter().find(|&id| doc.is_editable(id)).and_then(|id| doc.shape(id))
        else {
            return;
        };
        let deps = Deps::collect(doc, self.doc.uid(), [style]);
        let opacity = crate::appearance::opacity(self).unwrap_or(1.0);
        self.style_clipboard =
            Some(StyleClip { style: style.clone(), opacity, bounds: geometry.to_bezpath().bounding_box(), deps });
        self.info("Свойства скопированы");
    }

    /// «Вставить свойства»: оформление ложится на все выделенные фигуры одним шагом.
    /// Текстура сдвигается вместе с фигурой, градиент подгоняется под её рамку.
    pub(crate) fn paste_style(&mut self) {
        let Some(clip) = self.style_clipboard.clone() else { return };
        let group = ud_tools::next_group();
        let map = self.import_deps(&clip.deps, group);
        let style = map.map_or_else(|| clip.style.clone(), |m| m.style(clip.style.clone()));
        let doc = &self.doc.doc;
        let mut commands: Vec<Box<dyn Command>> = self
            .selected_shapes()
            .into_iter()
            .filter(|&id| doc.is_editable(id))
            .filter_map(|id| {
                let (geometry, current) = doc.shape(id)?;
                let bounds = geometry.to_bezpath().bounding_box();
                let shift = Affine::translate(bounds.center() - clip.bounds.center());
                let new = style.clone().transformed(shift).fitted(bounds);
                (new != *current).then(|| Box::new(SetStyle::new(id, new)) as Box<dyn Command>)
            })
            .collect();
        let changed =
            |id: &ud_model::NodeId| doc.is_editable(*id) && doc.node(*id).is_some_and(|n| n.opacity != clip.opacity);
        let faded = self.selection.iter().copied().filter(changed);
        commands.extend(faded.filter_map(|id| crate::appearance::opacity_command(doc, id, clip.opacity)));
        self.execute_all(commands, Some(group));
        self.doc.history.seal();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ud_model::{Paint, Rgba, StrokeStyle, Texture};

    #[test]
    fn deps_collect_brush_and_its_image_once() {
        let mut doc = Document::default();
        let pixels = ud_model::Pixels::new(1, 1, vec![0, 0, 0, 255]).unwrap();
        let image = doc.add_image(ImageAsset::new("p", "png", vec![1u8, 2, 3].into(), pixels));
        let mut add = AddBrush::new(BrushDef::new("s", BrushKind::default_stamp(image, (1, 1))));
        add.apply(&mut doc).unwrap();
        let brush = add.created().unwrap();
        let style = Style {
            fill: Some(Paint::Texture(Texture::at(image, ud_model::kurbo::Point::ZERO, 1.0))),
            stroke: Some(StrokeStyle {
                brush: Some(brush),
                paint: Paint::Solid(Rgba::BLACK),
                ..StrokeStyle::default()
            }),
            ..Style::default()
        };
        let deps = Deps::collect(&doc, 7, [&style, &style]);
        assert_eq!(deps.brushes.len(), 1);
        assert_eq!(deps.images.len(), 1, "картинка текстуры и кисти — одна");

        let other = doc.add_image(deps.images[0].1.clone());
        let images = HashMap::from([(image, other)]);
        let moved = brush_in_target(&deps.brushes[0].1, &images);
        assert_eq!(moved.kind.image(), Some(other));
    }
}
