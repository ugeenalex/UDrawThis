use crate::ExportError;
use kurbo::Affine;
use ud_model::{Document, NodeId};
use ud_render_cpu::{render_to_pixmap, tiny_skia::Pixmap};
use ud_scene::{SceneOptions, build_layer};

/// Самая большая сторона холста при экспорте.
const MAX_SIDE: u32 = 16_384;

/// Растр слоя размером с холст и габариты непрозрачных пикселей.
#[derive(Debug)]
pub struct LayerRaster {
    pub pixmap: Pixmap,
    /// `[x0, y0, x1, y1)` в пикселях, `None` — слой пуст.
    pub content: Option<[u32; 4]>,
}

impl LayerRaster {
    pub fn encode_png(&self, layer_name: &str) -> Result<Vec<u8>, ExportError> {
        self.pixmap.encode_png().map_err(|_| ExportError::Png(layer_name.to_owned()))
    }

    /// Центр содержимого (или холста, если слой пуст) — точка вращения части.
    #[must_use]
    pub fn content_center(&self) -> [f32; 2] {
        #[allow(clippy::cast_precision_loss)]
        let [x0, y0, x1, y1] =
            self.content.unwrap_or([0, 0, self.pixmap.width(), self.pixmap.height()]).map(|v| v as f32);
        [(x0 + x1) / 2.0, (y0 + y1) / 2.0]
    }
}

/// Слой без собственных прозрачности и режима наложения: они уходят
/// в метаданные формата. Скрытые слои тоже растеризуются.
pub fn rasterize_layer(doc: &Document, layer: NodeId) -> Result<LayerRaster, ExportError> {
    let (w, h) = (doc.canvas.width, doc.canvas.height);
    if w == 0 || h == 0 || w > MAX_SIDE || h > MAX_SIDE {
        return Err(ExportError::Canvas(w, h));
    }
    let ops = build_layer(doc, layer, SceneOptions { background: false, hidden_layers: true, layer_effects: false });
    let pixmap = render_to_pixmap(&ops, w, h, Affine::IDENTITY).ok_or(ExportError::Canvas(w, h))?;
    let content = alpha_bounds(&pixmap);
    Ok(LayerRaster { pixmap, content })
}

fn alpha_bounds(pixmap: &Pixmap) -> Option<[u32; 4]> {
    let w = pixmap.width();
    let mut bounds: Option<[u32; 4]> = None;
    for (i, px) in pixmap.pixels().iter().enumerate() {
        if px.alpha() == 0 {
            continue;
        }
        // Индекс пикселя меньше w·h ≤ 16384², помещается в u32.
        #[allow(clippy::cast_possible_truncation)]
        let (x, y) = ((i as u32) % w, (i as u32) / w);
        bounds = Some(match bounds {
            None => [x, y, x + 1, y + 1],
            Some([x0, y0, x1, y1]) => [x0.min(x), y0.min(y), x1.max(x + 1), y1.max(y + 1)],
        });
    }
    bounds
}
