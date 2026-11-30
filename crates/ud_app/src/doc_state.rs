use std::path::{Path, PathBuf};
use ud_model::{Command, CommandError, Document, History};

/// Открытый документ вместе с историей и путём файла.
#[derive(Debug, Default)]
pub struct DocState {
    pub doc: Document,
    pub history: History,
    pub path: Option<PathBuf>,
    /// Изменения вне истории (ссылки экспорта) тоже требуют сохранения.
    meta_dirty: bool,
}

impl DocState {
    #[must_use]
    pub fn opened(doc: Document, path: PathBuf) -> Self {
        Self { doc, history: History::default(), path: Some(path), meta_dirty: false }
    }

    pub fn execute(&mut self, cmd: Box<dyn Command>) -> Result<(), CommandError> {
        self.history.execute(&mut self.doc, cmd)
    }

    #[must_use]
    pub fn is_dirty(&self) -> bool {
        self.meta_dirty || self.history.is_dirty()
    }

    pub fn mark_meta_dirty(&mut self) {
        self.meta_dirty = true;
    }

    pub fn mark_saved(&mut self, path: &Path) {
        self.path = Some(path.to_owned());
        self.history.mark_saved();
        self.meta_dirty = false;
    }

    /// Имя документа для заголовка и диалогов.
    #[must_use]
    pub fn display_name(&self) -> String {
        self.path
            .as_deref()
            .and_then(Path::file_stem)
            .map_or_else(|| "Без имени".to_owned(), |s| s.to_string_lossy().into_owned())
    }
}
