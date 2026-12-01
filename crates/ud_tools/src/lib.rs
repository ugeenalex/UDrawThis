//! Инструменты рисования — конечные автоматы без GUI.
//!
//! Инструмент получает нормализованные события в координатах документа и
//! возвращает команды и оверлей. Документ он не меняет, поэтому его можно
//! тестировать, подавая последовательность событий.

mod bspline;
mod fill;
pub mod hit;
mod input;
mod node_edit;
pub mod pathfinder;
mod pen;
mod pencil;
mod select;
mod shape;
mod tool;
pub mod transform;

pub use bspline::BSplineTool;
pub use fill::FillTool;
pub use input::{InputEvent, Modifiers, PointerEvent, ToolKey};
pub use node_edit::NodeTool;
pub use pathfinder::{PathfinderError, pathfinder};
pub use pen::PenTool;
pub use pencil::PencilTool;
pub use select::SelectTool;
pub use shape::{ShapeKind, ShapeTool};
pub use tool::{Overlay, OverlayHandle, Tool, ToolCtx, ToolCursor, ToolOutput, next_group};
pub use ud_geom::BoolOp;

use ud_model::{Document, NodeId};

/// Проверяет, можно ли рисовать в слой; иначе — текст для строки состояния.
pub(crate) fn writable_layer(doc: &Document, layer: Option<NodeId>) -> Result<NodeId, String> {
    let id = layer.ok_or_else(|| "Нет активного слоя: создайте слой".to_owned())?;
    let node = doc.node(id).ok_or_else(|| "Активный слой удалён".to_owned())?;
    if node.locked {
        return Err(format!("Слой «{}» заблокирован", node.name));
    }
    if !node.visible {
        return Err(format!("Слой «{}» скрыт", node.name));
    }
    Ok(id)
}
