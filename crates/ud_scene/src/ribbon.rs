//! Кэш запечённых лент текстурных кистей: сцена собирается заново на каждую правку, а
//! меняется в ней обычно одна фигура. Перенос фигуры ленту тоже не меняет.

use crate::outline::STROKE_TOLERANCE;
use kurbo::{Affine, BezPath, PathEl, Point, Shape};
use std::sync::{Mutex, PoisonError};
use ud_brush::{Placement, PressureProfile, Ribbon};
use ud_model::{Pixels, TextureFlow};

/// Память под ленты, байты.
const CACHE_BYTES: usize = 256 << 20;
/// Сетка сравнения путей: перенос меняет последние знаки координат.
const GRID: f64 = 1024.0;

#[derive(Debug, PartialEq)]
struct Key {
    /// Путь от своего угла, в шагах сетки; у каждого элемента — свой код.
    path: Vec<i64>,
    width: u64,
    texture: u64,
    flow: TextureFlow,
    pressure: Option<PressureProfile>,
    place: Placement,
}

/// Недавно использованные — в конце. `None` — рисовать нечего.
static RIBBONS: Mutex<Vec<(Key, Option<Ribbon>)>> = Mutex::new(Vec::new());

fn relative(path: &BezPath, from: Point) -> Vec<i64> {
    let mut out = Vec::with_capacity(path.elements().len() * 3);
    let mut push = |code: i64, points: &[Point]| {
        out.push(code);
        for p in points {
            // Координаты документа далеки от границ i64.
            #[allow(clippy::cast_possible_truncation)]
            out.extend([p.x - from.x, p.y - from.y].map(|v| (v * GRID).round() as i64));
        }
    };
    for el in path.elements() {
        match *el {
            PathEl::MoveTo(p) => push(0, &[p]),
            PathEl::LineTo(p) => push(1, &[p]),
            PathEl::QuadTo(a, p) => push(2, &[a, p]),
            PathEl::CurveTo(a, b, p) => push(3, &[a, b, p]),
            PathEl::ClosePath => push(4, &[]),
        }
    }
    out
}

const fn bytes(ribbon: Option<&Ribbon>) -> usize {
    match ribbon {
        Some(r) => r.pixels.width() as usize * r.pixels.height() as usize * 4,
        None => 0,
    }
}

/// Лента вдоль `path` из кэша или новая.
pub fn cached(
    path: &BezPath,
    width: f64,
    texture: &Pixels,
    flow: TextureFlow,
    pressure: Option<&PressureProfile>,
    place: Placement,
) -> Option<Ribbon> {
    let corner = path.bounding_box().origin();
    let moved = |r: &Ribbon| Ribbon { origin: r.origin + corner.to_vec2(), ..r.clone() };
    let key = Key {
        path: relative(path, corner),
        width: width.to_bits(),
        texture: texture.key(),
        flow,
        pressure: pressure.cloned(),
        place,
    };
    let mut cache = RIBBONS.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some(i) = cache.iter().position(|(k, _)| *k == key) {
        let entry = cache.remove(i);
        let found = entry.1.as_ref().map(moved);
        cache.push(entry);
        return found;
    }
    drop(cache);
    let local = Affine::translate(-corner.to_vec2()) * path.clone();
    let ribbon = ud_brush::ribbon(&local, width, texture, flow, pressure, place, STROKE_TOLERANCE);
    let found = ribbon.as_ref().map(moved);
    let mut cache = RIBBONS.lock().unwrap_or_else(PoisonError::into_inner);
    cache.push((key, ribbon));
    let mut total: usize = cache.iter().map(|(_, r)| bytes(r.as_ref())).sum();
    while total > CACHE_BYTES && cache.len() > 1 {
        total -= bytes(cache.remove(0).1.as_ref());
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn moved_shape_reuses_its_ribbon() {
        let px = Pixels::new(30, 10, vec![255; 1200]).unwrap();
        let mut path = BezPath::new();
        path.move_to((0.3, 0.7));
        path.curve_to((40.0, 0.0), (50.0, 60.0), (120.1, 33.3));
        let a = cached(&path, 8.0, &px, TextureFlow::Stroke, None, Placement::default()).unwrap();
        let moved = Affine::translate((17.123_456, -3.3)) * path;
        let b = cached(&moved, 8.0, &px, TextureFlow::Stroke, None, Placement::default()).unwrap();
        assert_eq!(a.pixels.key(), b.pixels.key());
        assert!((b.origin - a.origin - kurbo::Vec2::new(17.123_456, -3.3)).hypot() < 1e-9);
    }
}
