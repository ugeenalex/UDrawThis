//! Формат проекта UKeyAnimate `.ukey`, версия 1 (UKeyAnimate 0.10).
//!
//! Крейт содержит только типы, проверку инвариантов и запись файла.
//! Логики редактора здесь нет, поэтому его можно вынести в общий крейт
//! и подключить в самом UKeyAnimate.

mod slots;
mod types;
mod validate;

use std::{fs, io, path::Path};

pub use slots::{PartId, Slot, SlotVec};
pub use types::*;
pub use validate::ValidationError;

/// Последняя версия формата, которую понимает крейт.
pub const FORMAT_VERSION: u32 = 1;
/// MIME-тип файла проекта.
pub const MIME: &str = "application/x-ukeyanimate";

#[derive(Debug, thiserror::Error)]
pub enum UkeyError {
    #[error("ошибка ввода-вывода: {0}")]
    Io(#[from] io::Error),
    #[error("некорректный JSON: {0}")]
    Json(#[from] serde_json::Error),
    #[error("версия формата {found} новее поддерживаемой {FORMAT_VERSION}")]
    UnsupportedVersion { found: u32 },
    #[error("файл нарушает правила формата: {0}")]
    Invalid(#[from] ValidationError),
}

impl Project {
    /// Разбирает и проверяет проект из строки JSON.
    pub fn from_json(text: &str) -> Result<Self, UkeyError> {
        let version = serde_json::from_str::<VersionProbe>(text)?.version;
        if version > FORMAT_VERSION {
            return Err(UkeyError::UnsupportedVersion { found: version });
        }
        let project: Project = serde_json::from_str(text)?;
        project.validate()?;
        Ok(project)
    }

    /// Читает проект с диска.
    pub fn load(path: impl AsRef<Path>) -> Result<Self, UkeyError> {
        Self::from_json(&fs::read_to_string(path)?)
    }

    /// Сериализует проект в форматированный JSON после проверки инвариантов.
    pub fn to_json(&self) -> Result<String, UkeyError> {
        self.validate()?;
        Ok(serde_json::to_string_pretty(self)?)
    }

    /// Записывает проект атомарно: `<имя>.tmp`, затем переименование, как это делает UKeyAnimate.
    pub fn save(&self, path: impl AsRef<Path>) -> Result<(), UkeyError> {
        write_atomic(path.as_ref(), self.to_json()?.as_bytes())?;
        Ok(())
    }
}

/// Атомарная запись файла через временный файл рядом с целевым.
pub fn write_atomic(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let mut tmp = path.as_os_str().to_owned();
    tmp.push(".tmp");
    fs::write(&tmp, bytes)?;
    fs::rename(&tmp, path)
}

#[derive(serde::Deserialize)]
struct VersionProbe {
    version: u32,
}
