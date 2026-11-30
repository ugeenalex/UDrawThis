//! Геометрические алгоритмы, не зависящие от модели документа.

mod fit;
mod smooth;

pub use fit::fit_cubics;
pub use smooth::StrokeSmoother;
