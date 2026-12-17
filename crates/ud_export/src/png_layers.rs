use crate::image::{ImageOptions, ImageTarget, export_images};
use crate::{ExportError, ExportReport, Exporter};
use std::path::Path;
use ud_model::Document;

/// PNG по слоям в папку + манифест `layers.json`: адаптер [`export_images`]
/// с настройками по умолчанию (обрезка по рисунку, только видимые, 100 %).
#[derive(Debug, Default)]
pub struct PngLayersExporter {
    pub options: ImageOptions,
}

impl Exporter for PngLayersExporter {
    fn id(&self) -> &'static str {
        "png-layers"
    }

    fn export(&self, doc: &Document, dir: &Path) -> Result<ExportReport, ExportError> {
        export_images(doc, &ImageTarget::Layers, &self.options, dir)
    }
}
