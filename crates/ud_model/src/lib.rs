//! Модель документа UDrawThis.
//!
//! Крейт не зависит от GUI и GPU: документ, узлы, стили, команды и история
//! правок. Любое изменение документа идёт через [`Command`], поэтому
//! undo/redo, автосохранение и экспорт видят один поток изменений.

mod blend;
mod brush;
mod color;
pub mod command;
mod document;
mod effect;
mod geometry;
mod history;
mod ids;
mod image;
mod node;
mod primitive;
mod style;

pub use blend::BlendMode;
pub use brush::{BrushDef, BrushFolder, BrushId, BrushKind, TextureFlow};
pub use color::Rgba;
pub use command::{Command, CommandError};
pub use document::{Canvas, Document, DocumentError, ExportLinks, Guides, NodeTree, RemovedSubtree};
pub use effect::{Effect, EffectKind, EffectType, NoiseDistribution, active_effects, effects_margin};
pub use geometry::{BSpline, BezierNode, BezierPath, Geometry, NodeType, Pose, StrokeSample};
pub use history::{GroupKey, History};
pub use ids::NodeId;
pub use image::{ImageAsset, ImageId, Pixels};
pub use node::{Node, NodeKind, NodeProps};
pub use primitive::{CornerInfo, MAX_PINCH, MAX_SIDES, Primitive};
pub use style::{
    FillRule, Gradient, GradientKind, GradientStop, LineCap, LineJoin, Paint, PaintTarget, StrokeAlign, StrokeStyle,
    Style, Texture,
};

/// Реэкспорт геометрии, чтобы зависимые крейты брали ту же версию kurbo.
pub use kurbo;
