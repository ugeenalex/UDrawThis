use serde::{Deserialize, Serialize};
use std::fmt;

/// Стабильный идентификатор узла документа.
///
/// Вместо `SlotMap` из документа архитектуры используется счётчик `u64`:
/// undo удаления должен вернуть узел под тем же ключом, а `SlotMap` не умеет
/// вставку по заданному ключу. Ключи никогда не переиспользуются.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(transparent)]
pub struct NodeId(u64);

impl NodeId {
    pub(crate) const fn from_raw(raw: u64) -> Self {
        Self(raw)
    }

    #[must_use]
    pub const fn raw(self) -> u64 {
        self.0
    }
}

impl fmt::Display for NodeId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "#{}", self.0)
    }
}
