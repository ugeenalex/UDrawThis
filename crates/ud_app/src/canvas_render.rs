//! Вывод документа в текстуру холста: GPU (vello) с откатом на CPU (tiny-skia).
//!
//! Текстура непрозрачная: в неё рисуется и рабочая область, и фон/шахматка
//! холста. Так не важно, в каком виде альфы бэкенд отдаёт пиксели
//! (vello — без премультипликации, tiny-skia — с ней).

use eframe::egui::{self, TextureHandle, TextureId, TextureOptions};
use eframe::egui_wgpu;
use kurbo::{Affine, BezPath, Rect, Shape};
use uare_ui::export as checker;
use ud_model::{Document, FillRule, NodeId, Rgba};
use ud_render_cpu::{EffectBaker, render_to_pixmap};
use ud_render_vello::{VelloBackend, VelloTarget};
use ud_scene::{DrawOp, SceneOptions, build_document};

const SHADOW: Rgba = Rgba::new(0.0, 0.0, 0.0, 0.3);

/// Цвет документа в точке `pos` (пипетка) при масштабе `zoom`, как его видно на холсте:
/// со смешением слоёв и фоном документа. `None` — там прозрачно.
#[must_use]
pub fn sample(doc: &Document, pos: kurbo::Point, zoom: f64) -> Option<[u8; 3]> {
    let ops = build_document(doc, SceneOptions::default());
    // Единственный пиксель накрывает точку своим центром.
    let transform = Affine::translate((0.5, 0.5)) * Affine::scale(zoom) * Affine::translate(-pos.to_vec2());
    let pixel = render_to_pixmap(&ops, 1, 1, transform)?.pixel(0, 0)?.demultiply();
    (pixel.alpha() > 0).then(|| [pixel.red(), pixel.green(), pixel.blue()])
}

/// Какой бэкенд рисует холст.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BackendKind {
    Gpu,
    Cpu,
}

impl BackendKind {
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Gpu => "GPU (vello)",
            Self::Cpu => "CPU (tiny-skia)",
        }
    }
}

enum Gpu {
    Untried,
    /// `baker` запекает слои с эффектами на CPU: у vello нет попиксельных фильтров.
    Ready {
        backend: Box<VelloBackend>,
        target: VelloTarget,
        texture: Option<TextureId>,
        baker: EffectBaker,
    },
    Failed,
}

pub struct CanvasRenderer {
    gpu: Gpu,
    /// Подложка и документ последнего кадра; первые `backdrop_len` операций — подложка.
    ops: Vec<DrawOp>,
    backdrop_len: usize,
    /// Для какой ревизии (она у всех документов своя) и группы собран документ в `ops`:
    /// зум и сдвиг холста его не пересобирают.
    scene: Option<(u64, Option<NodeId>)>,
    cpu_texture: Option<TextureHandle>,
    /// Эффекты и на CPU — готовыми картинками: зум и сдвиг их не пересчитывают.
    cpu_baker: EffectBaker,
    shown: Option<TextureId>,
    active: BackendKind,
}

impl Default for CanvasRenderer {
    fn default() -> Self {
        // UDRAWTHIS_RENDERER=cpu принудительно включает CPU-рендер (старые GPU, отладка).
        let force_cpu = std::env::var("UDRAWTHIS_RENDERER").is_ok_and(|v| v.eq_ignore_ascii_case("cpu"));
        Self {
            gpu: if force_cpu { Gpu::Failed } else { Gpu::Untried },
            ops: Vec::new(),
            backdrop_len: 0,
            scene: None,
            cpu_texture: None,
            cpu_baker: EffectBaker::default(),
            shown: None,
            active: BackendKind::Cpu,
        }
    }
}

impl CanvasRenderer {
    #[must_use]
    pub const fn texture(&self) -> Option<TextureId> {
        self.shown
    }

    #[must_use]
    pub const fn backend(&self) -> BackendKind {
        self.active
    }

    /// Перерисовывает текстуру размером `size` физических пикселей.
    /// `view` — документ → физические пиксели.
    #[allow(clippy::too_many_arguments)]
    pub fn render(
        &mut self,
        ctx: &egui::Context,
        render_state: Option<&egui_wgpu::RenderState>,
        doc: &Document,
        focus: Option<NodeId>,
        view: Affine,
        size: [u32; 2],
        workspace: egui::Color32,
    ) {
        let [r, g, b, a] = workspace.to_normalized_gamma_f32();
        let backdrop = backdrop(doc, view, size, f64::from(ctx.pixels_per_point()), Rgba::new(r, g, b, a));
        let mut ops = std::mem::take(&mut self.ops);
        let len = backdrop.len();
        let scene = Some((doc.revision(), focus));
        if self.scene == scene {
            ops.splice(..self.backdrop_len, backdrop);
        } else {
            ops = backdrop;
            ops.extend(build_document(doc, SceneOptions { background: false, focus, ..SceneOptions::default() }));
        }

        if let Some(rs) = render_state
            && self.render_gpu(rs, &ops, view, size)
        {
            self.active = BackendKind::Gpu;
        } else {
            self.render_cpu(ctx, &ops, view, size);
            self.active = BackendKind::Cpu;
        }
        (self.ops, self.backdrop_len, self.scene) = (ops, len, scene);
    }

    fn render_gpu(&mut self, rs: &egui_wgpu::RenderState, ops: &[DrawOp], view: Affine, size: [u32; 2]) -> bool {
        if matches!(self.gpu, Gpu::Untried) {
            self.gpu = match VelloBackend::new(&rs.device, &rs.queue) {
                Ok(backend) => Gpu::Ready {
                    backend: Box::new(backend),
                    target: VelloTarget::new(&rs.device, size[0], size[1]),
                    texture: None,
                    baker: EffectBaker::default(),
                },
                Err(err) => {
                    log::warn!("vello недоступен, холст рисуется на CPU: {err}");
                    Gpu::Failed
                }
            };
        }
        let Gpu::Ready { backend, target, texture, baker } = &mut self.gpu else { return false };

        let resized = (target.width, target.height) != (size[0].max(1), size[1].max(1));
        if resized {
            *target = VelloTarget::new(&rs.device, size[0], size[1]);
        }
        let ops = baker.bake(ops, view, size);
        if let Err(err) = backend.try_render(&ops, view, target) {
            log::warn!("ошибка vello, переключаюсь на CPU: {err}");
            if let Some(id) = texture.take() {
                rs.renderer.write().free_texture(&id);
            }
            self.gpu = Gpu::Failed;
            return false;
        }

        let mut egui_renderer = rs.renderer.write();
        let id = match *texture {
            Some(id) => {
                if resized {
                    egui_renderer.update_egui_texture_from_wgpu_texture(
                        &rs.device,
                        &target.view,
                        wgpu::FilterMode::Nearest,
                        id,
                    );
                }
                id
            }
            None => {
                let id = egui_renderer.register_native_texture(&rs.device, &target.view, wgpu::FilterMode::Nearest);
                *texture = Some(id);
                id
            }
        };
        self.shown = Some(id);
        true
    }

    fn render_cpu(&mut self, ctx: &egui::Context, ops: &[DrawOp], view: Affine, size: [u32; 2]) {
        let ops = self.cpu_baker.bake(ops, view, size);
        let Some(pixmap) = render_to_pixmap(&ops, size[0], size[1], view) else { return };
        let dims = [pixmap.width() as usize, pixmap.height() as usize];
        let image = egui::ColorImage::from_rgba_premultiplied(dims, pixmap.data());
        let texture = match &mut self.cpu_texture {
            Some(texture) => {
                texture.set(image, TextureOptions::NEAREST);
                texture
            }
            None => self.cpu_texture.insert(ctx.load_texture("udrawthis-canvas", image, TextureOptions::NEAREST)),
        };
        self.shown = Some(texture.id());
    }
}

/// Рабочая область, тень и фон (или шахматка) холста в координатах документа; `ppp` —
/// физических пикселей на точку экрана. Шахматка — как `uare_ui::export::checkerboard`.
fn backdrop(doc: &Document, view: Affine, size: [u32; 2], ppp: f64, workspace: Rgba) -> Vec<DrawOp> {
    let fill = |rect: Rect, color: Rgba| DrawOp::solid(rect.to_path(0.1), FillRule::NonZero, color);
    let inverse = view.inverse();
    let screen = Rect::new(0.0, 0.0, f64::from(size[0]), f64::from(size[1]));
    let visible = inverse.transform_rect_bbox(screen);
    let canvas = Rect::new(0.0, 0.0, f64::from(doc.canvas.width), f64::from(doc.canvas.height));
    // Пикселей экрана на единицу документа.
    let scale = view.as_coeffs()[0].abs().max(1e-6);

    // фон рабочей области — с запасом и не зависит от сдвига: слои с размытием фона
    // запекаются вместе с тем, что под ними, и сдвиг холста не должен их пересчитывать
    let workspace_rect = Rect::new(-1e6, -1e6, 1e6, 1e6);
    let mut ops = vec![fill(workspace_rect, workspace), fill(canvas + kurbo::Vec2::new(3.0, 4.0) / scale, SHADOW)];
    match doc.canvas.background {
        Some(bg) if bg.a >= 1.0 => ops.push(fill(canvas, bg)),
        background => {
            let area = canvas.intersect(visible);
            if area.area() > 0.0 {
                let gray = |v: u8| Rgba::from_rgba8([v, v, v, 255]);
                let cell = f64::from(checker::CHECKER_CELL) * ppp / scale;
                ops.push(fill(area, gray(checker::CHECKER_LIGHT)));
                let dark = gray(checker::CHECKER_DARK);
                ops.push(DrawOp::solid(checker_cells(canvas, area, cell), FillRule::EvenOdd, dark));
            }
            if let Some(bg) = background {
                ops.push(fill(canvas, bg));
            }
        }
    }
    ops
}

/// Тёмные клетки шахматки, привязанной к углу холста, только в видимой части: чётные строки
/// и нечётные столбцы полосами под правило `EvenOdd`. По клетке на операцию их были бы тысячи.
fn checker_cells(canvas: Rect, area: Rect, cell: f64) -> BezPath {
    let mut out = BezPath::new();
    let mut stripes = |parity: i64, from: f64, to: f64, rect: &dyn Fn(f64, f64) -> Rect| {
        #[allow(clippy::cast_possible_truncation)]
        let index = |v: f64| (v / cell).floor() as i64;
        for i in (index(from)..=index(to)).filter(|i| i.rem_euclid(2) == parity) {
            #[allow(clippy::cast_precision_loss)]
            let start = i as f64 * cell;
            let stripe = rect(start, start + cell).intersect(area);
            if stripe.area() > 0.0 {
                out.extend(stripe.path_elements(0.1));
            }
        }
    };
    stripes(0, area.y0 - canvas.y0, area.y1 - canvas.y0, &|a, b| {
        Rect::new(area.x0, canvas.y0 + a, area.x1, canvas.y0 + b)
    });
    stripes(1, area.x0 - canvas.x0, area.x1 - canvas.x0, &|a, b| {
        Rect::new(canvas.x0 + a, area.y0, canvas.x0 + b, area.y1)
    });
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn checker_covers_only_visible_area() {
        let canvas = Rect::new(0.0, 0.0, 100.0, 100.0);
        let area = Rect::new(5.0, 0.0, 40.0, 25.0);
        let path = checker_cells(canvas, area, 10.0);
        assert_eq!(path.bounding_box(), area);
        for (x, y) in (0..40).flat_map(|x| (0..25).map(move |y| (x, y))) {
            let p = kurbo::Point::new(f64::from(x) + 0.5, f64::from(y) + 0.5);
            let dark = area.contains(p) && (x / 10 + y / 10) % 2 == 0;
            assert_eq!(path.winding(p) % 2 != 0, dark, "{p:?}");
        }
    }
}
