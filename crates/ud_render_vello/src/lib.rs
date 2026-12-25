//! GPU-бэкенд холста: vello рисует сцену в собственную текстуру wgpu,
//! которую приложение показывает в egui как обычную картинку.
//!
//! Перенесено из ветки этапа 1 с vello и адаптировано к общему `DrawOp`,
//! поэтому холст на GPU и экспорт PNG через tiny-skia строятся одним сборщиком.

mod atlas;

use atlas::Atlas;
use kurbo::{Affine, Rect, Shape};
use peniko::{
    BlendMode as PenikoBlend, Blob, Color, ColorStop, Compose, Extend, Fill, Gradient, ImageAlphaType, ImageBrush,
    ImageData, ImageFormat, ImageQuality, Mix,
};
use std::collections::HashMap;
use std::sync::Arc;
use ud_model::{BlendMode, FillRule, Pixels, Rgba};
use ud_scene::{DrawOp, OpPaint, RenderBackend};
use vello::{AaConfig, AaSupport, RenderParams, Renderer, RendererOptions, Scene};

/// Формат, который vello пишет через storage-текстуру.
pub const TARGET_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;

/// Текстура-цель с её размером в пикселях.
pub struct VelloTarget {
    pub view: wgpu::TextureView,
    pub width: u32,
    pub height: u32,
}

impl VelloTarget {
    #[must_use]
    pub fn new(device: &wgpu::Device, width: u32, height: u32) -> Self {
        let (width, height) = (width.max(1), height.max(1));
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("udrawthis-canvas"),
            size: wgpu::Extent3d { width, height, depth_or_array_layers: 1 },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: TARGET_FORMAT,
            usage: wgpu::TextureUsages::STORAGE_BINDING | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        });
        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        Self { view, width, height }
    }
}

pub struct VelloBackend {
    device: wgpu::Device,
    queue: wgpu::Queue,
    renderer: Renderer,
    scene: Scene,
    /// Были ли картинки в прошлом кадре. vello 0.12 заменяет атлас картинок
    /// пустым 1×1 в кадре без картинок, но помнит прежние места в атласе и не
    /// загружает их снова: без пометки «грязные» они остаются невидимыми.
    had_images: bool,
    atlas: Atlas,
    anchor: ImageData,
    /// Цель служебных кадров очистки атласа.
    scratch: Option<VelloTarget>,
}

impl VelloBackend {
    pub fn new(device: &wgpu::Device, queue: &wgpu::Queue) -> Result<Self, vello::Error> {
        let renderer = Renderer::new(
            device,
            RendererOptions { antialiasing_support: AaSupport::area_only(), ..Default::default() },
        )?;
        Ok(Self {
            device: device.clone(),
            queue: queue.clone(),
            renderer,
            scene: Scene::new(),
            had_images: false,
            atlas: Atlas::default(),
            anchor: atlas::anchor(),
            scratch: None,
        })
    }

    /// Рисует сцену; ошибка GPU возвращается вызывающему (он может откатиться на CPU).
    pub fn try_render(&mut self, ops: &[DrawOp], transform: Affine, target: &VelloTarget) -> Result<(), vello::Error> {
        let used = pictures(ops);
        let images = self.atlas.fit(&used);
        if self.atlas.crowded(&images) {
            self.sweep_atlas()?;
        }
        self.scene.reset();
        if !images.is_empty() {
            draw_unseen(&mut self.scene, &self.anchor);
        }
        let screen = Rect::new(0.0, 0.0, f64::from(target.width), f64::from(target.height));
        let drawn = used.iter().map(Pixels::key).zip(&images).collect();
        encode(&mut self.scene, ops, transform, screen, &drawn);
        if !self.had_images {
            self.renderer.mark_override_image_dirty(&self.anchor);
            for pixels in &images {
                self.renderer.mark_override_image_dirty(&image_data(pixels));
            }
        }
        self.had_images = !images.is_empty();
        self.draw(target)
    }

    /// Убирает из атласа картинки прошлых кадров: несколько пустых кадров, чтобы vello счёл
    /// их старыми, и картинка, которой не хватит места.
    fn sweep_atlas(&mut self) -> Result<(), vello::Error> {
        let scratch = self.scratch.take().unwrap_or_else(|| VelloTarget::new(&self.device, 1, 1));
        for pass in 0..=atlas::KEPT_FRAMES {
            self.scene.reset();
            draw_unseen(&mut self.scene, &self.anchor);
            if pass == atlas::KEPT_FRAMES {
                draw_unseen(&mut self.scene, &atlas::sweeper());
            }
            self.draw(&scratch)?;
        }
        self.scratch = Some(scratch);
        Ok(())
    }

    fn draw(&mut self, target: &VelloTarget) -> Result<(), vello::Error> {
        self.renderer.render_to_texture(
            &self.device,
            &self.queue,
            &self.scene,
            &target.view,
            &RenderParams {
                base_color: Color::TRANSPARENT,
                width: target.width,
                height: target.height,
                antialiasing_method: AaConfig::Area,
            },
        )
    }
}

impl RenderBackend for VelloBackend {
    type Target = VelloTarget;

    fn render(&mut self, ops: &[DrawOp], transform: Affine, target: &mut VelloTarget) {
        if let Err(err) = self.try_render(ops, transform, target) {
            log::error!("ошибка рендера vello: {err}");
        }
    }
}

/// Картинки сцены по порядку, каждая один раз.
fn pictures(ops: &[DrawOp]) -> Vec<Pixels> {
    let mut seen = std::collections::HashSet::new();
    ops.iter()
        .filter_map(|op| match op {
            DrawOp::Fill { paint: OpPaint::Image { pixels, .. }, .. } => Some(pixels),
            _ => None,
        })
        .filter(|pixels| seen.insert(pixels.key()))
        .cloned()
        .collect()
}

/// Картинка в сцене, но далеко за её краем: в атлас попадает, на экран — нет.
fn draw_unseen(scene: &mut Scene, image: &ImageData) {
    let away = Rect::new(-1002.0, -1002.0, -1001.0, -1001.0);
    scene.fill(Fill::NonZero, Affine::IDENTITY, &ImageBrush::new(image.clone()), None, &away);
}

/// Кодирует сцену; `images` — что рисовать вместо каждой картинки (см. [`Atlas::fit`]).
fn encode(scene: &mut Scene, ops: &[DrawOp], transform: Affine, screen: Rect, images: &HashMap<u64, &Pixels>) {
    let mut depth = 0usize;
    for (i, op) in ops.iter().enumerate() {
        match op {
            // Слой изолируется по видимой области в пикселях цели.
            DrawOp::PushLayer { blend, opacity, .. } => {
                let area = layer_area(&ops[i + 1..], transform, screen);
                scene.push_layer(Fill::NonZero, map_blend(*blend), *opacity, Affine::IDENTITY, &area);
                depth += 1;
            }
            DrawOp::PushMask => {
                let mask = PenikoBlend::new(Mix::Normal, Compose::DestIn);
                scene.push_layer(Fill::NonZero, mask, 1.0, Affine::IDENTITY, &screen);
                depth += 1;
            }
            DrawOp::Fill { path, rule, paint: OpPaint::Solid(color) } => {
                scene.fill(map_rule(*rule), transform, to_color(*color), None, path);
            }
            DrawOp::Fill {
                path,
                rule,
                paint: OpPaint::Image { pixels, transform: image_xf, opacity, repeat, smooth },
            } => {
                let extend = if *repeat { Extend::Repeat } else { Extend::Pad };
                let fitted = images.get(&pixels.key()).copied().unwrap_or(pixels);
                let side = |full: u32, now: u32| f64::from(full) / f64::from(now);
                let image_xf = *image_xf
                    * Affine::scale_non_uniform(
                        side(pixels.width(), fitted.width()),
                        side(pixels.height(), fitted.height()),
                    );
                let brush = ImageBrush::new(image_data(fitted))
                    .with_extend(extend)
                    .with_quality(if *smooth { ImageQuality::Medium } else { ImageQuality::Low })
                    .with_alpha(*opacity);
                scene.fill(map_rule(*rule), transform, &brush, Some(image_xf), path);
            }
            DrawOp::Fill { path, rule, paint: OpPaint::Gradient { radial, start, end, stops } } => {
                #[allow(clippy::cast_possible_truncation)]
                let gradient = if *radial {
                    Gradient::new_radial(*start, start.distance(*end) as f32)
                } else {
                    Gradient::new_linear(*start, *end)
                };
                let stops: Vec<ColorStop> = stops.iter().map(|s| (s.offset, to_color(s.color)).into()).collect();
                scene.fill(map_rule(*rule), transform, &gradient.with_stops(stops.as_slice()), None, path);
            }
            DrawOp::PopLayer if depth > 0 => {
                scene.pop_layer();
                depth -= 1;
            }
            DrawOp::PopLayer => {}
        }
    }
    for _ in 0..depth {
        scene.pop_layer();
    }
}

/// Область слоя, открытого перед `ops`: прозрачной фигуре буфер во весь экран не нужен.
/// Для вложенных слоёв и масок — весь экран.
fn layer_area(ops: &[DrawOp], transform: Affine, screen: Rect) -> Rect {
    let mut area: Option<Rect> = None;
    for op in ops {
        match op {
            DrawOp::Fill { path, .. } => {
                let bounds = transform.transform_rect_bbox(path.bounding_box());
                area = Some(area.map_or(bounds, |a| a.union(bounds)));
            }
            DrawOp::PopLayer => break,
            DrawOp::PushLayer { .. } | DrawOp::PushMask => return screen,
        }
    }
    // пиксель запаса — на сглаживание краёв
    area.map_or(screen, |a| a.inflate(1.0, 1.0).intersect(screen))
}

/// Данные картинки для vello. Ключ блоба берётся из пикселей модели: он не меняется
/// между кадрами, и vello не загружает картинку в атлас заново.
fn image_data(pixels: &Pixels) -> ImageData {
    let data: Arc<dyn AsRef<[u8]> + Send + Sync> = pixels.shared();
    ImageData {
        data: Blob::from_raw_parts(data, pixels.key()),
        format: ImageFormat::Rgba8,
        alpha_type: ImageAlphaType::AlphaPremultiplied,
        width: pixels.width(),
        height: pixels.height(),
    }
}

fn to_color(c: Rgba) -> Color {
    Color::new([c.r, c.g, c.b, c.a])
}

const fn map_rule(rule: FillRule) -> Fill {
    match rule {
        FillRule::NonZero => Fill::NonZero,
        FillRule::EvenOdd => Fill::EvenOdd,
    }
}

fn map_blend(blend: BlendMode) -> PenikoBlend {
    let mix = match blend {
        BlendMode::Normal => Mix::Normal,
        BlendMode::Multiply => Mix::Multiply,
        BlendMode::Screen => Mix::Screen,
        BlendMode::Overlay => Mix::Overlay,
        BlendMode::Darken => Mix::Darken,
        BlendMode::Lighten => Mix::Lighten,
        BlendMode::ColorDodge => Mix::ColorDodge,
        BlendMode::ColorBurn => Mix::ColorBurn,
        BlendMode::HardLight => Mix::HardLight,
        BlendMode::SoftLight => Mix::SoftLight,
        BlendMode::Difference => Mix::Difference,
        BlendMode::Exclusion => Mix::Exclusion,
        BlendMode::Hue => Mix::Hue,
        BlendMode::Saturation => Mix::Saturation,
        BlendMode::Color => Mix::Color,
        BlendMode::Luminosity => Mix::Luminosity,
    };
    PenikoBlend::new(mix, Compose::SrcOver)
}
