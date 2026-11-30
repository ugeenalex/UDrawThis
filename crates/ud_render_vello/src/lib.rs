//! Рендер холста UDrawThis на GPU через vello в собственную текстуру.
//!
//! Текстура потом показывается в egui как обычная картинка, поэтому
//! бэкенд не зависит от GUI и может быть заменён CPU-рендером.

use kurbo::{Affine, Rect, RoundedRect};
use peniko::{Color, Fill};
use ud_scene::DrawOp;
use vello::{AaConfig, RenderParams, Renderer, RendererOptions, Scene};

/// Формат, который vello умеет писать через storage-текстуру.
pub const TARGET_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;

/// Всё, что нужно для одного кадра вьюпорта.
pub struct Frame<'a> {
    /// Размер вьюпорта в физических пикселях.
    pub size: (u32, u32),
    /// Документ → пиксели вьюпорта (пан, зум и масштаб экрана).
    pub view: Affine,
    pub canvas: Rect,
    pub canvas_fill: Option<Color>,
    pub pasteboard: Color,
    pub content: &'a [DrawOp],
    /// Превью инструмента и рамки поверх документа.
    pub overlay: &'a [DrawOp],
}

struct Target {
    view: wgpu::TextureView,
    size: (u32, u32),
}

pub struct VelloCanvas {
    renderer: Renderer,
    scene: Scene,
    target: Option<Target>,
}

/// Результат кадра: вид текстуры и признак того, что текстура пересоздана.
pub struct Rendered<'a> {
    pub view: &'a wgpu::TextureView,
    pub recreated: bool,
}

impl VelloCanvas {
    pub fn new(device: &wgpu::Device) -> Result<Self, vello::Error> {
        let renderer = Renderer::new(
            device,
            RendererOptions {
                antialiasing_support: vello::AaSupport::area_only(),
                ..Default::default()
            },
        )?;
        Ok(Self {
            renderer,
            scene: Scene::new(),
            target: None,
        })
    }

    pub fn render(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        frame: &Frame<'_>,
    ) -> Result<Rendered<'_>, vello::Error> {
        let (w, h) = (frame.size.0.max(1), frame.size.1.max(1));
        let recreated = self.target.as_ref().is_none_or(|t| t.size != (w, h));
        if recreated {
            self.target = Some(Target {
                view: create_target(device, w, h),
                size: (w, h),
            });
        }

        self.scene.reset();
        encode(
            &mut self.scene,
            frame,
            Rect::new(0.0, 0.0, f64::from(w), f64::from(h)),
        );

        let target = self.target.as_ref().expect("цель создана выше");
        self.renderer.render_to_texture(
            device,
            queue,
            &self.scene,
            &target.view,
            &RenderParams {
                base_color: frame.pasteboard,
                width: w,
                height: h,
                antialiasing_method: AaConfig::Area,
            },
        )?;
        Ok(Rendered {
            view: &target.view,
            recreated,
        })
    }
}

fn create_target(device: &wgpu::Device, width: u32, height: u32) -> wgpu::TextureView {
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("udrawthis-canvas"),
        size: wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: TARGET_FORMAT,
        usage: wgpu::TextureUsages::STORAGE_BINDING | wgpu::TextureUsages::TEXTURE_BINDING,
        view_formats: &[],
    });
    texture.create_view(&wgpu::TextureViewDescriptor::default())
}

fn encode(scene: &mut Scene, frame: &Frame<'_>, screen: Rect) {
    let canvas_on_screen = frame.view.transform_rect_bbox(frame.canvas);
    scene.draw_blurred_rounded_rect(
        Affine::translate((0.0, 3.0)),
        canvas_on_screen,
        Color::new([0.0, 0.0, 0.0, 0.35]),
        0.0,
        6.0,
    );
    match frame.canvas_fill {
        Some(fill) => scene.fill(Fill::NonZero, frame.view, fill, None, &frame.canvas),
        None => draw_checkerboard(scene, canvas_on_screen, screen),
    }
    draw_ops(scene, frame.content, frame.view, screen);
    draw_ops(scene, frame.overlay, frame.view, screen);
}

fn draw_ops(scene: &mut Scene, ops: &[DrawOp], view: Affine, screen: Rect) {
    for op in ops {
        match op {
            // Слои изолируются в экранных координатах по видимой области.
            DrawOp::PushLayer { blend, alpha } => {
                scene.push_layer(Fill::NonZero, *blend, *alpha, Affine::IDENTITY, &screen);
            }
            DrawOp::Fill {
                path,
                rule,
                brush,
                transform,
            } => {
                scene.fill(*rule, view * *transform, brush, None, path);
            }
            DrawOp::PopLayer => scene.pop_layer(),
        }
    }
}

/// Шахматка под прозрачным холстом, клетка 8 px экрана; рисуется только видимая часть.
fn draw_checkerboard(scene: &mut Scene, area: Rect, screen: Rect) {
    const CELL: f64 = 8.0;
    let visible = area.intersect(screen);
    if visible.is_zero_area() {
        return;
    }
    scene.fill(
        Fill::NonZero,
        Affine::IDENTITY,
        Color::new([1.0, 1.0, 1.0, 1.0]),
        None,
        &visible,
    );
    scene.push_clip_layer(
        Fill::NonZero,
        Affine::IDENTITY,
        &RoundedRect::from_rect(visible, 0.0),
    );
    let dark = Color::new([0.85, 0.85, 0.85, 1.0]);
    let first_col = ((visible.x0 - area.x0) / CELL).floor() as i64;
    let first_row = ((visible.y0 - area.y0) / CELL).floor() as i64;
    let last_col = ((visible.x1 - area.x0) / CELL).ceil() as i64;
    let last_row = ((visible.y1 - area.y0) / CELL).ceil() as i64;
    for row in first_row..last_row {
        for col in first_col..last_col {
            if (row + col) % 2 == 0 {
                continue;
            }
            let x = area.x0 + col as f64 * CELL;
            let y = area.y0 + row as f64 * CELL;
            scene.fill(
                Fill::NonZero,
                Affine::IDENTITY,
                dark,
                None,
                &Rect::new(x, y, x + CELL, y + CELL),
            );
        }
    }
    scene.pop_layer();
}
