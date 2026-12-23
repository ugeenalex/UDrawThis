use crate::ExportError;
use kurbo::Affine;
use ud_model::{Document, NodeId};
use ud_render_cpu::render_to_pixmap;
use ud_render_cpu::tiny_skia::{IntRect, Pixmap};
use ud_scene::{SceneOptions, build_layer_with_folders};

/// Самая большая сторона холста при экспорте.
pub(crate) const MAX_SIDE: u32 = 16_384;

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

    /// Содержимое, обрезанное по непрозрачным пикселям, и смещение его левого
    /// верхнего угла на холсте. Пустой слой — прозрачный пиксель в (0, 0).
    pub fn cropped(&self, layer_name: &str) -> Result<CroppedSprite, ExportError> {
        let [x0, y0, x1, y1] = self.content.unwrap_or([0, 0, 1, 1]);
        #[allow(clippy::cast_possible_wrap)]
        let rect = IntRect::from_xywh(x0 as i32, y0 as i32, x1 - x0, y1 - y0)
            .ok_or_else(|| ExportError::Png(layer_name.to_owned()))?;
        let pixmap = self.pixmap.clone_rect(rect).ok_or_else(|| ExportError::Png(layer_name.to_owned()))?;
        let png = pixmap.encode_png().map_err(|_| ExportError::Png(layer_name.to_owned()))?;
        Ok(CroppedSprite { png, offset: [x0, y0], size: [pixmap.width(), pixmap.height()] })
    }
}

/// PNG по границам рисунка слоя.
#[derive(Debug, Clone)]
pub struct CroppedSprite {
    pub png: Vec<u8>,
    /// Левый верхний угол картинки на холсте, пиксели.
    pub offset: [u32; 2],
    pub size: [u32; 2],
}

/// Слой без собственных прозрачности и режима наложения: они уходят
/// в метаданные формата. Эффекты слоя и его папок запекаются в пиксели.
/// Скрытые слои тоже растеризуются.
pub fn rasterize_layer(doc: &Document, layer: NodeId) -> Result<LayerRaster, ExportError> {
    let (w, h) = (doc.canvas.width, doc.canvas.height);
    if w == 0 || h == 0 || w > MAX_SIDE || h > MAX_SIDE {
        return Err(ExportError::Canvas(w, h));
    }
    let ops = build_layer_with_folders(
        doc,
        layer,
        SceneOptions {
            background: false,
            hidden_layers: true,
            layer_effects: false,
            focus: None,
            references: true,
            own: true,
            clip: false,
        },
    );
    let pixmap = render_to_pixmap(&ops, w, h, Affine::IDENTITY).ok_or(ExportError::Canvas(w, h))?;
    let content = alpha_bounds(&pixmap);
    Ok(LayerRaster { pixmap, content })
}

pub(crate) fn alpha_bounds(pixmap: &Pixmap) -> Option<[u32; 4]> {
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
