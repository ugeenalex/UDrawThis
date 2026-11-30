//! Геометрические алгоритмы, не зависящие от модели документа.

pub mod boolean;
mod fit;
mod smooth;

pub use boolean::BoolOp;
pub use fit::fit_cubics;
pub use smooth::StrokeSmoother;
