//! Модель документа UDrawThis.
//!
//! Модель не знает ни о GUI, ни о GPU. Изменять документ можно только командами
//! ([`Command`]), поэтому undo/redo, автосохранение и экспорт видят один поток изменений.

mod command;
mod document;
mod style;

pub use command::{AddNode, Command, History, RemoveNode, SetVisible};
pub use document::{Canvas, Document, Geometry, Node, NodeId, NodeKind, Primitive, StrokeSample};
pub use style::{BlendMode, FillRule, GradientStop, Paint, PlainStroke, Rgba, Style};
