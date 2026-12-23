//! Контуры обводок: полоса вокруг пути и её обрезка фигурой, с кэшем.
//!
//! Сцена собирается заново на каждую правку, а меняется в ней обычно одна фигура.
//! Контуры — самая дорогая часть сборки, поэтому готовые переживают кадр.

use kurbo::{BezPath, PathEl};
use std::collections::HashMap;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::sync::{LazyLock, Mutex, PoisonError};
use ud_brush::PressureProfile;
use ud_geom::boolean::{BoolOp, Region, combine_paths};
use ud_model::{BrushKind, FillRule, LineCap, LineJoin, StrokeAlign, StrokeStyle};

/// Допуск аппроксимации обводок в единицах документа.
pub const STROKE_TOLERANCE: f64 = 0.05;

/// Допуск сплющивания при обрезке обводки контуром: мельче, чем у самой обводки,
/// чтобы грани ломаной не были видны при увеличении.
const CLIP_TOLERANCE: f64 = 0.01;

/// Простая обводка с нажимом: круглый кончик без сужений.
const PLAIN_PRESSURE_STROKE: BrushKind = BrushKind::Profile { taper_start: 0.0, taper_end: 0.0, taper_min: 1.0 };

/// Обводка фигуры `path` с правилом заливки `rule`: полоса `band` ([`band`]), обрезанная
/// по положению `align`.
pub fn aligned(band: BezPath, path: &BezPath, rule: FillRule, align: StrokeAlign) -> BezPath {
    match align {
        StrokeAlign::Center => band,
        StrokeAlign::Inside => overlay(&band, FillRule::NonZero, path, rule, BoolOp::Intersect),
        StrokeAlign::Outside => overlay(&band, FillRule::NonZero, path, rule, BoolOp::Subtract),
    }
}

/// Полоса обводки вокруг контура. Для обводки внутри или снаружи она вдвое шире:
/// лишнюю половину потом закрывает или отрезает сама фигура.
pub fn band(
    path: &BezPath,
    stroke: &StrokeStyle,
    align: StrokeAlign,
    brush: Option<&BrushKind>,
    pressure: Option<&PressureProfile>,
) -> BezPath {
    let width = if align == StrokeAlign::Center { stroke.width } else { stroke.width * 2.0 };
    let (cap, join) = (stroke.cap, stroke.join);
    let same = |key: &Key| match key {
        Key::Band { path: p, width: w, cap: c, join: j, brush: b, pressure: pr } => {
            w.to_bits() == width.to_bits()
                && (*c, *j) == (cap, join)
                && b.as_ref() == brush
                && pr.as_ref() == pressure
                && p == path
        }
        Key::Clip { .. } => false,
    };
    let key = || Key::Band { path: path.clone(), width, cap, join, brush: brush.cloned(), pressure: pressure.cloned() };
    cached(fingerprint(&[path], width.to_bits()), same, key, || match (brush, pressure) {
        (None, None) => kurbo::stroke(
            path.iter(),
            &kurbo::Stroke::new(width).with_join(map_join(join)).with_caps(map_cap(cap)),
            &kurbo::StrokeOpts::default(),
            STROKE_TOLERANCE,
        ),
        (kind, pressure) => ud_brush::outline_with_pressure(
            path,
            width,
            kind.unwrap_or(&PLAIN_PRESSURE_STROKE),
            pressure,
            STROKE_TOLERANCE,
        ),
    })
}

/// `a` и `b` (со своим правилом заливки) под операцией `op`; результат — ломаные
/// под ненулевое правило.
pub fn overlay(a: &BezPath, a_rule: FillRule, b: &BezPath, b_rule: FillRule, op: BoolOp) -> BezPath {
    let even_odd = [a_rule, b_rule].map(|r| r == FillRule::EvenOdd);
    let same = |key: &Key| match key {
        Key::Clip { a: ka, b: kb, even_odd: e, op: o } => (*e, *o) == (even_odd, op) && ka == a && kb == b,
        Key::Band { .. } => false,
    };
    let key = || Key::Clip { a: a.clone(), b: b.clone(), even_odd, op };
    cached(fingerprint(&[a, b], op as u64), same, key, || polygons(&combine_paths(a, b, even_odd, op, CLIP_TOLERANCE)))
}

fn polygons(region: &Region) -> BezPath {
    let mut out = BezPath::new();
    for contour in region.iter().flatten() {
        for (i, &[x, y]) in contour.iter().enumerate() {
            if i == 0 { out.move_to((x, y)) } else { out.line_to((x, y)) }
        }
        out.close_path();
    }
    out
}

const fn map_cap(cap: LineCap) -> kurbo::Cap {
    match cap {
        LineCap::Butt => kurbo::Cap::Butt,
        LineCap::Round => kurbo::Cap::Round,
        LineCap::Square => kurbo::Cap::Square,
    }
}

const fn map_join(join: LineJoin) -> kurbo::Join {
    match join {
        LineJoin::Miter => kurbo::Join::Miter,
        LineJoin::Round => kurbo::Join::Round,
        LineJoin::Bevel => kurbo::Join::Bevel,
    }
}

/// Из чего посчитан контур.
enum Key {
    Band {
        path: BezPath,
        width: f64,
        cap: LineCap,
        join: LineJoin,
        brush: Option<BrushKind>,
        pressure: Option<PressureProfile>,
    },
    Clip {
        a: BezPath,
        b: BezPath,
        even_odd: [bool; 2],
        op: BoolOp,
    },
}

/// Готовые контуры в двух поколениях: попадания переезжают в свежее, а когда оно
/// заполнено, старое выбрасывается целиком — вместе с тем, что давно не рисовали.
#[derive(Default)]
struct Cache {
    fresh: HashMap<u64, (Key, BezPath)>,
    old: HashMap<u64, (Key, BezPath)>,
    /// Элементов путей в `fresh`.
    weight: usize,
}

/// Предел поколения в элементах путей (≈ 50 МБ).
const GENERATION_WEIGHT: usize = 1_000_000;

static CACHE: LazyLock<Mutex<Cache>> = LazyLock::new(Mutex::default);

fn cached(
    hash: u64,
    same: impl Fn(&Key) -> bool,
    key: impl FnOnce() -> Key,
    build: impl FnOnce() -> BezPath,
) -> BezPath {
    let lock = || CACHE.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some(found) = lock().get(hash, same) {
        return found;
    }
    // считаем без замка: рядом может строиться предпросмотр экспорта
    let out = build();
    lock().insert(hash, key(), out.clone());
    out
}

impl Cache {
    fn get(&mut self, hash: u64, same: impl Fn(&Key) -> bool) -> Option<BezPath> {
        if let Some((key, out)) = self.fresh.get(&hash) {
            return same(key).then(|| out.clone());
        }
        let (key, out) = self.old.remove(&hash).filter(|(key, _)| same(key))?;
        let found = out.clone();
        self.insert(hash, key, out);
        Some(found)
    }

    fn insert(&mut self, hash: u64, key: Key, out: BezPath) {
        let weight = out.elements().len()
            + match &key {
                Key::Band { path, .. } => path.elements().len(),
                Key::Clip { a, b, .. } => a.elements().len() + b.elements().len(),
            };
        if self.weight + weight > GENERATION_WEIGHT {
            self.old = std::mem::take(&mut self.fresh);
            self.weight = 0;
        }
        self.weight += weight;
        self.fresh.insert(hash, (key, out));
    }
}

/// Отпечаток координат: по нему кэш ищется без перебора; совпадение ключа проверяется отдельно.
fn fingerprint(paths: &[&BezPath], salt: u64) -> u64 {
    let mut hasher = DefaultHasher::new();
    (salt, paths.len()).hash(&mut hasher);
    for el in paths.iter().flat_map(|p| p.elements()) {
        let points: &[kurbo::Point] = match el {
            PathEl::MoveTo(p) | PathEl::LineTo(p) => &[*p],
            PathEl::QuadTo(a, b) => &[*a, *b],
            PathEl::CurveTo(a, b, c) => &[*a, *b, *c],
            PathEl::ClosePath => &[],
        };
        for p in points {
            (p.x.to_bits(), p.y.to_bits()).hash(&mut hasher);
        }
    }
    hasher.finish()
}

#[cfg(test)]
mod tests {
    use super::*;
    use kurbo::{Rect, Shape};

    /// Разные параметры одного пути не путаются, повторный запрос даёт то же самое.
    #[test]
    fn cache_keeps_variants_apart() {
        let path = Rect::new(0.0, 0.0, 100.0, 60.0).to_path(0.1);
        let width = |w: f64, join, align| {
            let stroke = StrokeStyle { width: w, join, ..StrokeStyle::default() };
            band(&path, &stroke, align, None, None)
        };
        for _ in 0..2 {
            let thin = width(4.0, LineJoin::Round, StrokeAlign::Center).bounding_box();
            assert!((thin.x0 + 2.0).abs() < 0.05, "{thin:?}");
            let wide = width(4.0, LineJoin::Round, StrokeAlign::Outside).bounding_box();
            assert!((wide.x0 + 4.0).abs() < 0.05, "{wide:?}");
            assert_ne!(
                width(4.0, LineJoin::Miter, StrokeAlign::Center),
                width(4.0, LineJoin::Bevel, StrokeAlign::Center)
            );
        }
    }

    /// Переполненное поколение не растёт без предела, а недавнее остаётся доступным.
    #[test]
    fn cache_is_bounded() {
        let mut cache = Cache::default();
        let mut big = BezPath::new();
        big.move_to((0.0, 0.0));
        for i in 0..GENERATION_WEIGHT / 4 {
            big.line_to((f64::from(u32::try_from(i).unwrap()), 1.0));
        }
        let key = || Key::Clip { a: BezPath::new(), b: BezPath::new(), even_odd: [false; 2], op: BoolOp::Union };
        for hash in 0..20 {
            cache.insert(hash, key(), big.clone());
            assert!(cache.weight <= GENERATION_WEIGHT);
        }
        assert!(cache.fresh.len() + cache.old.len() <= 8);
        assert!(cache.get(19, |_| true).is_some() && cache.get(0, |_| true).is_none());
    }
}
