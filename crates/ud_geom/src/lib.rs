//! Геометрические алгоритмы, не зависящие от модели документа.

pub mod boolean;
mod exact;
mod fit;
mod smooth;

pub use boolean::BoolOp;
pub use exact::{boolean, to_path};
pub use fit::fit_cubics;
pub use smooth::StrokeSmoother;
