//! Маска на GPU совпадает с маской на CPU. Без видеокарты и программного Vulkan тест ничего
//! не проверяет.

use kurbo::{Affine, Circle, Rect, Shape};
use ud_model::{BlendMode, FillRule, Rgba};
use ud_render_vello::{TARGET_FORMAT, VelloBackend, VelloTarget};
use ud_scene::DrawOp;

const SIDE: u32 = 256;

fn device() -> Option<(wgpu::Device, wgpu::Queue)> {
    let instance = wgpu::Instance::default();
    let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions::default())).ok()?;
    let limits = adapter.limits();
    let desc = wgpu::DeviceDescriptor { required_limits: limits, ..Default::default() };
    pollster::block_on(adapter.request_device(&desc)).ok()
}

fn gpu(ops: &[DrawOp]) -> Option<Vec<u8>> {
    let (device, queue) = device()?;
    let mut backend = VelloBackend::new(&device, &queue).ok()?;
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: None,
        size: wgpu::Extent3d { width: SIDE, height: SIDE, depth_or_array_layers: 1 },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: TARGET_FORMAT,
        usage: wgpu::TextureUsages::STORAGE_BINDING | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
    });
    let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
    let target = VelloTarget { view, width: SIDE, height: SIDE };
    backend.try_render(ops, Affine::IDENTITY, &target).unwrap();
    let buffer = device.create_buffer(&wgpu::BufferDescriptor {
        label: None,
        size: u64::from(SIDE * SIDE * 4),
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
    encoder.copy_texture_to_buffer(
        texture.as_image_copy(),
        wgpu::TexelCopyBufferInfo {
            buffer: &buffer,
            layout: wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(SIDE * 4), rows_per_image: None },
        },
        wgpu::Extent3d { width: SIDE, height: SIDE, depth_or_array_layers: 1 },
    );
    queue.submit([encoder.finish()]);
    buffer.slice(..).map_async(wgpu::MapMode::Read, |r| r.unwrap());
    device.poll(wgpu::PollType::wait_indefinitely()).unwrap();
    Some(buffer.slice(..).get_mapped_range().unwrap().to_vec())
}

#[test]
fn mask_matches_cpu() {
    let layer = || DrawOp::PushLayer { blend: BlendMode::Normal, opacity: 1.0, effects: Vec::new() };
    let fill = |path, c: [f32; 4]| DrawOp::solid(path, FillRule::NonZero, Rgba::new(c[0], c[1], c[2], c[3]));
    let ops = [
        fill(Rect::new(0.0, 0.0, 256.0, 100.0).to_path(0.1), [0.0, 0.0, 1.0, 1.0]),
        layer(),
        fill(Rect::new(20.0, 20.0, 240.0, 240.0).to_path(0.1), [1.0, 0.0, 0.0, 1.0]),
        DrawOp::PushMask,
        fill(Circle::new((90.0, 100.0), 60.0).to_path(0.1), [0.0, 0.0, 0.0, 1.0]),
        fill(Rect::new(180.0, 60.0, 250.0, 200.0).to_path(0.1), [0.0, 1.0, 0.0, 0.5]),
        DrawOp::PopLayer,
        DrawOp::PopLayer,
    ];
    let Some(gpu) = gpu(&ops) else {
        eprintln!("GPU нет");
        return;
    };
    let cpu = ud_render_cpu::render_to_pixmap(&ops, SIDE, SIDE, Affine::IDENTITY).unwrap();
    // vello отдаёт пиксели не умноженными на прозрачность
    let at = |x: u32, y: u32| {
        let i = ((y * SIDE + x) * 4) as usize;
        [gpu[i], gpu[i + 1], gpu[i + 2], gpu[i + 3]]
    };
    for (x, y) in [(90, 80), (90, 140), (200, 80), (200, 150), (245, 150), (30, 230), (160, 50), (160, 200), (5, 5)] {
        let c = cpu.pixel(x, y).unwrap().demultiply();
        let (g, c) = (at(x, y), [c.red(), c.green(), c.blue(), c.alpha()]);
        assert!(g.iter().zip(c).all(|(a, b)| a.abs_diff(b) <= 3), "{x},{y}: GPU {g:?}, CPU {c:?}");
    }
}

/// Буфер прозрачной фигуры ограничен её рамкой: края и цвет — как в экспорте.
#[test]
fn faded_shape_matches_cpu() {
    let red = DrawOp::solid(
        Rect::new(60.0, 60.0, 180.0, 180.0).to_path(0.1),
        FillRule::NonZero,
        Rgba::new(1.0, 0.0, 0.0, 1.0),
    );
    let black = DrawOp::solid(Rect::new(40.0, 40.0, 100.0, 200.0).to_path(0.1), FillRule::NonZero, Rgba::BLACK);
    let under = DrawOp::solid(Rect::new(0.0, 0.0, 256.0, 256.0).to_path(0.1), FillRule::NonZero, Rgba::WHITE);
    let layer = DrawOp::PushLayer { blend: BlendMode::Normal, opacity: 0.5, effects: Vec::new() };
    let ops = [under, layer, red, black, DrawOp::PopLayer];
    let Some(gpu) = gpu(&ops) else {
        eprintln!("GPU нет");
        return;
    };
    let cpu = ud_render_cpu::render_to_pixmap(&ops, SIDE, SIDE, Affine::IDENTITY).unwrap();
    for (x, y) in [(40, 40), (41, 199), (80, 80), (99, 120), (120, 120), (179, 179), (39, 80), (181, 100), (5, 5)] {
        let i = ((y * SIDE + x) * 4) as usize;
        let c = cpu.pixel(x, y).unwrap().demultiply();
        let (g, c) = (&gpu[i..i + 4], [c.red(), c.green(), c.blue(), c.alpha()]);
        assert!(g.iter().zip(c).all(|(a, b)| a.abs_diff(b) <= 3), "{x},{y}: GPU {g:?}, CPU {c:?}");
    }
}
