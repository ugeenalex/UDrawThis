use crate::slug::slug;
use crate::{ExportError, ExportReport, Exporter, rasterize_layer, write_atomic};
use serde::Serialize;
use std::fs;
use std::path::Path;
use ud_model::{BlendMode, Document};

/// PNG по слоям в папку + манифест `layers.json` (порядок, прозрачность, режим).
#[derive(Debug, Default)]
pub struct PngLayersExporter;

#[derive(Serialize)]
struct Manifest<'a> {
    generator: &'static str,
    canvas: [u32; 2],
    /// Снизу вверх.
    layers: Vec<ManifestLayer<'a>>,
}

#[derive(Serialize)]
struct ManifestLayer<'a> {
    name: &'a str,
    file: String,
    z: usize,
    visible: bool,
    opacity: f32,
    blend: BlendMode,
    /// Габариты содержимого `[x0, y0, x1, y1]`.
    content: Option<[u32; 4]>,
}

impl Exporter for PngLayersExporter {
    fn id(&self) -> &'static str {
        "png-layers"
    }

    fn export(&self, doc: &Document, dir: &Path) -> Result<ExportReport, ExportError> {
        fs::create_dir_all(dir).map_err(ExportError::io(dir))?;
        let mut report = ExportReport::default();
        let mut layers = Vec::new();
        // Папки не экспортируются: их видимость и прозрачность переходят на вложенные слои.
        for (z, id) in doc.drawing_layers().into_iter().enumerate() {
            let Some(node) = doc.node(id) else { continue };
            let (visible, opacity) = doc.effective_visibility(id);
            let raster = rasterize_layer(doc, id)?;
            let file = format!("{z:02}_{}.png", slug(&node.name));
            let path = dir.join(&file);
            write_atomic(&path, &raster.encode_png(&node.name)?)?;
            report.files.push(path);
            layers.push(ManifestLayer {
                name: &node.name,
                file,
                z,
                visible,
                opacity,
                blend: node.blend,
                content: raster.content,
            });
        }
        let manifest = Manifest {
            generator: concat!("UDrawThis ", env!("CARGO_PKG_VERSION")),
            canvas: [doc.canvas.width, doc.canvas.height],
            layers,
        };
        let path = dir.join("layers.json");
        write_atomic(&path, serde_json::to_string_pretty(&manifest)?.as_bytes())?;
        report.files.push(path);
        Ok(report)
    }
}
