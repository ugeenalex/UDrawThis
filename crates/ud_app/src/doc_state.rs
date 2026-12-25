use crate::i18n::tr;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use ud_model::{Canvas, Document, History};

/// Открытый документ вместе с историей и путём файла.
#[derive(Debug)]
pub struct DocState {
    pub doc: Document,
    pub history: History,
    pub path: Option<PathBuf>,
    /// Изменения вне истории (ссылки экспорта) тоже требуют сохранения.
    meta_dirty: bool,
    /// Номер безымянного документа: «Без имени 2», «Без имени 3»…
    untitled: u32,
    /// Уникальный в процессе ключ: буфер обмена узнаёт по нему документ-источник.
    uid: u64,
}

fn next_uid() -> u64 {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    NEXT.fetch_add(1, Ordering::Relaxed)
}

/// Номер следующего документа без файла.
fn next_untitled() -> u32 {
    static NEXT: AtomicU32 = AtomicU32::new(1);
    NEXT.fetch_add(1, Ordering::Relaxed)
}

impl Default for DocState {
    fn default() -> Self {
        Self {
            // кисти — в библиотеке, рисунок хранит только использованные
            doc: Document::with_defaults(Canvas::default(), "Слой 1", Vec::new()),
            history: History::default(),
            path: None,
            meta_dirty: false,
            untitled: 1,
            uid: next_uid(),
        }
    }
}

impl DocState {
    /// Новый документ с заданным холстом (стартовый экран): имя слоя на языке интерфейса.
    #[must_use]
    pub fn new_sized(canvas: Canvas) -> Self {
        let doc = Document::with_defaults(canvas, &format!("{} 1", tr("Слой")), Vec::new());
        Self { doc, untitled: next_untitled(), ..Self::default() }
    }

    /// Документ из копии автосохранения: не сохранён, даже если у него есть файл.
    #[must_use]
    pub fn recovered(doc: Document, path: Option<PathBuf>) -> Self {
        let untitled = if path.is_none() { next_untitled() } else { 1 };
        Self { doc, path, untitled, meta_dirty: true, ..Self::default() }
    }

    #[must_use]
    pub fn opened(doc: Document, path: PathBuf) -> Self {
        Self { doc, path: Some(path), ..Self::default() }
    }

    #[must_use]
    pub const fn uid(&self) -> u64 {
        self.uid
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

    /// Имя документа для вкладки, заголовка и диалогов (безымянный — на языке интерфейса).
    #[must_use]
    pub fn display_name(&self) -> String {
        self.path.as_deref().and_then(Path::file_stem).map_or_else(
            || match self.untitled {
                0 | 1 => tr("Без имени").to_owned(),
                n => format!("{} {n}", tr("Без имени")),
            },
            |s| s.to_string_lossy().into_owned(),
        )
    }
}
