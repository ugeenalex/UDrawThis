//! Экспорт документа: в `.ukey` для UKeyAnimate (слой — часть со спрайтом
//! по границам рисунка) и картинками PNG ([`image`]): вся рабочая область,
//! слои по отдельности или выбранные объекты. Форматы — адаптеры за [`Exporter`].

pub mod image;
mod png_layers;
mod raster;
mod slug;
pub mod svg;
pub mod ukey;

pub use image::{
    FileFormat, ImageOptions, ImageTarget, Plan, PlannedImage, RasterImage, export_images, plan, render_artboard,
    render_nodes,
};
pub use png_layers::PngLayersExporter;
pub use raster::{CroppedSprite, LayerRaster, rasterize_layer};
pub use ukey::UkeyExporter;

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use ud_model::Document;

#[derive(Debug, thiserror::Error)]
pub enum ExportError {
    #[error("ошибка файла {path}: {source}")]
    Io { path: PathBuf, source: std::io::Error },
    #[error("не удалось закодировать PNG слоя «{0}»")]
    Png(String),
    #[error("холст пустой или слишком большой: {0}×{1}")]
    Canvas(u32, u32),
    #[error("картинка слишком большая: {0}×{1} (сторона не больше 16384)")]
    TooLarge(u32, u32),
    #[error("нечего экспортировать: рисунок пуст")]
    Empty,
    #[error("ошибка JSON: {0}")]
    Json(#[from] serde_json::Error),
    #[error("файл .ukey версии {0} не поддерживается (известна версия {max})", max = ukey::FORMAT_VERSION)]
    UkeyVersion(u32),
    #[error("файл .ukey повреждён: {0}")]
    UkeyInvalid(String),
}

impl ExportError {
    pub(crate) fn io(path: &Path) -> impl FnOnce(std::io::Error) -> Self + '_ {
        move |source| Self::Io { path: path.to_owned(), source }
    }
}

/// Итог экспорта для строки состояния.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct ExportReport {
    pub files: Vec<PathBuf>,
    pub created: usize,
    pub updated: usize,
    pub warnings: Vec<String>,
}

impl ExportReport {
    #[must_use]
    pub fn summary(&self) -> String {
        let mut text = format!("Файлов записано: {}", self.files.len());
        if self.created + self.updated > 0 {
            text += &format!(", частей новых: {}, обновлённых: {}", self.created, self.updated);
        }
        for w in &self.warnings {
            text += &format!(". {w}");
        }
        text
    }
}

pub trait Exporter {
    fn id(&self) -> &'static str;
    fn export(&self, doc: &Document, out: &Path) -> Result<ExportReport, ExportError>;
}

/// Атомарная запись: временный файл рядом и переименование.
pub(crate) fn write_atomic(path: &Path, bytes: &[u8]) -> Result<(), ExportError> {
    let mut tmp_name = path.file_name().unwrap_or_default().to_os_string();
    tmp_name.push(".tmp");
    let tmp = path.with_file_name(tmp_name);
    let result = fs::File::create(&tmp)
        .and_then(|mut f| f.write_all(bytes).and_then(|()| f.sync_all()))
        .and_then(|()| fs::rename(&tmp, path));
    if result.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    result.map_err(ExportError::io(path))
}
