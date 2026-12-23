//! Инструменты рисования — конечные автоматы без GUI.
//!
//! Инструмент получает нормализованные события в координатах документа и
//! возвращает команды и оверлей. Документ он не меняет, поэтому его можно
//! тестировать, подавая последовательность событий.

pub mod align;
mod bspline;
mod corners;
mod fill;
pub mod gradient;
pub mod hit;
mod input;
mod node_edit;
pub mod path_edit;
pub mod pathfinder;
mod pen;
mod pencil;
mod quick_nodes;
mod select;
mod shape;
pub mod snap;
mod tool;
pub mod transform;

pub use bspline::BSplineTool;
pub use fill::FillTool;
pub use gradient::{GradientOverlay, GradientTool, snap_angle_deg};
pub use input::{InputEvent, Modifiers, PointerEvent, ToolKey};
pub use node_edit::NodeTool;
pub use path_edit::PathEditError;
pub use pathfinder::{PathfinderError, pathfinder};
pub use pen::PenTool;
pub use pencil::PencilTool;
pub use quick_nodes::QuickNodes;
pub use select::SelectTool;
pub use shape::{ShapeKind, ShapeTool};
pub use snap::{SnapLine, Snapper};
pub use tool::{Overlay, OverlayHandle, ShapeParams, Tool, ToolCtx, ToolCursor, ToolOutput, next_group};
pub use ud_geom::BoolOp;

use ud_model::{Document, Geometry, NodeId, Paint, Rgba, Style};

/// Стиль новой фигуры: градиенты подогнаны под её рамку, а фигура без заливки
/// и обводки получает чёрную заливку, иначе она была бы невидимой.
pub(crate) fn new_shape_style(ctx: &ToolCtx<'_>, geometry: &Geometry) -> Style {
    let mut style = ctx.style.clone().fitted(kurbo::Shape::bounding_box(&geometry.to_bezpath()));
    if style.fill.is_none() && style.stroke.is_none() {
        style.fill = Some(Paint::Solid(Rgba::BLACK));
    }
    style
}

/// Проверяет, можно ли рисовать в слой; иначе — текст для строки состояния.
pub(crate) fn writable_layer(doc: &Document, layer: Option<NodeId>) -> Result<NodeId, String> {
    let id = layer.ok_or_else(|| "Нет активного слоя: создайте слой".to_owned())?;
    doc.node(id).ok_or_else(|| "Активный слой удалён".to_owned())?;
    // папка запрещает правку всего, что в ней: иначе нарисованное нельзя было бы даже выбрать
    let Some(node) = doc.blocker(id) else { return Ok(id) };
    Err(match (node.is_folder(), node.locked) {
        (false, true) => format!("Слой «{}» заблокирован", node.name),
        (false, false) => format!("Слой «{}» скрыт", node.name),
        (true, true) => format!("Папка «{}» заблокирована", node.name),
        (true, false) => format!("Папка «{}» скрыта", node.name),
    })
}
