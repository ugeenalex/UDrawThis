//! Место в атласе картинок vello.
//!
//! vello 0.12 держит все картинки в одной текстуре не больше 8192×8192, а картинки прошлых
//! кадров убирает, только когда они не нужны уже три кадра. Не поместилась картинка —
//! её размеры обнуляются, шейдер делит на ноль и зачерняет всё под ней и над ней. Поэтому:
//! картинки, которым вместе не хватает атласа, уменьшаются ([`Atlas::fit`]), а перед
//! кадром, где новой картинке не нашлось бы места, атлас очищается ([`Atlas::crowded`]).
//!
//! Место считается точно: после очистки в атласе лежит только [`anchor`] 1×1, дальше vello
//! кладёт новые картинки в порядке сцены, и [`Layout`] повторяет это тем же алгоритмом.

use guillotiere::{AtlasAllocator, size2};
use peniko::{Blob, ImageAlphaType, ImageData, ImageFormat};
use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::Arc;
use ud_model::Pixels;

/// Наибольшая сторона атласа vello.
const SIDE: u32 = 8192;
const SIDE_I: i32 = SIDE.cast_signed();
/// Пока картинки последних кадров меньше, vello сам расширяет атлас и убирает старое; дальше
/// атлас чистится в первый раз, и его раскладка становится известна.
const TRACKED_PX: u64 = (SIDE as u64 * SIDE as u64) / 4;
/// Столько прошлых кадров vello не трогает их картинки.
pub(crate) const KEPT_FRAMES: usize = 2;

/// Раскладка атласа с последней очистки.
struct Layout {
    atlas: AtlasAllocator,
    placed: HashSet<u64>,
}

impl Layout {
    fn new() -> Self {
        let mut layout = Self { atlas: AtlasAllocator::new(size2(SIDE_I, SIDE_I)), placed: HashSet::new() };
        layout.place(0, [1, 1]);
        layout
    }

    /// Кладёт картинку, если её ещё нет; `false` — нет места.
    fn place(&mut self, key: u64, [w, h]: [u32; 2]) -> bool {
        if self.placed.contains(&key) {
            return true;
        }
        let (Ok(w), Ok(h)) = (i32::try_from(w), i32::try_from(h)) else { return false };
        let fits = w <= SIDE_I && h <= SIDE_I && self.atlas.allocate(size2(w, h)).is_some();
        if fits {
            self.placed.insert(key);
        }
        fits
    }
}

#[derive(Default)]
pub(crate) struct Atlas {
    /// `None` — атлас ещё не чистили.
    layout: Option<Layout>,
    /// Картинки последних кадров: ключ → площадь.
    recent: VecDeque<HashMap<u64, u64>>,
    /// Уменьшенные вдвое `level` раз копии: ключ исходника и `level`.
    reduced: HashMap<(u64, u32), Pixels>,
}

impl Atlas {
    /// Картинки сцены `used` (без повторов, по порядку), которым вместе есть место в атласе:
    /// по одной на каждый исходник. Уменьшаются самые большие.
    pub(crate) fn fit(&mut self, used: &[Pixels]) -> Vec<Pixels> {
        let mut levels = vec![0; used.len()];
        let packs = |levels: &[u32]| {
            let mut layout = Layout::new();
            used.iter().zip(levels).all(|(p, &l)| layout.place(p.key(), reduced_size(p, l)))
        };
        while !packs(&levels) {
            let area = |i: usize| {
                let [w, h] = reduced_size(&used[i], levels[i]);
                u64::from(w) * u64::from(h)
            };
            let Some(largest) = (0..used.len()).max_by_key(|&i| area(i)).filter(|&i| area(i) > 1) else { break };
            levels[largest] += 1;
        }
        let mut old = std::mem::take(&mut self.reduced);
        used.iter()
            .zip(levels)
            .map(|(pixels, level)| {
                if level == 0 {
                    return pixels.clone();
                }
                let small = old.remove(&(pixels.key(), level)).unwrap_or_else(|| reduce(pixels, level));
                self.reduced.insert((pixels.key(), level), small.clone());
                small
            })
            .collect()
    }

    /// Нужно ли очистить атлас перед кадром с картинками `images`; запоминает кадр.
    pub(crate) fn crowded(&mut self, images: &[Pixels]) -> bool {
        let fits = |layout: &mut Layout| images.iter().all(|p| layout.place(p.key(), [p.width(), p.height()]));
        let crowded = match &mut self.layout {
            Some(layout) => !fits(layout),
            None => {
                let area = |p: &Pixels| u64::from(p.width()) * u64::from(p.height());
                self.recent.push_back(images.iter().map(|p| (p.key(), area(p))).collect());
                if self.recent.len() > KEPT_FRAMES + 1 {
                    self.recent.pop_front();
                }
                let all: HashMap<u64, u64> = self.recent.iter().flatten().map(|(&key, &px)| (key, px)).collect();
                all.values().sum::<u64>() > TRACKED_PX
            }
        };
        if crowded {
            self.recent.clear();
            // `fit` уже проверил, что в пустой атлас всё помещается
            fits(self.layout.insert(Layout::new()));
        }
        crowded
    }
}

fn reduced_size(pixels: &Pixels, level: u32) -> [u32; 2] {
    [pixels.width(), pixels.height()].map(|v| v.checked_shr(level).unwrap_or(0).max(1))
}

/// Уменьшает картинку в 2^`level` раз усреднением.
fn reduce(pixels: &Pixels, level: u32) -> Pixels {
    let [w, h] = reduced_size(pixels, level);
    let (sw, sh) = (pixels.width() as usize, pixels.height() as usize);
    // отрезок исходника под точкой `i` из `n`
    let span = |i: u32, n: u32, side: usize| {
        let (i, n) = (i as usize, n as usize);
        i * side / n..((i + 1) * side).div_ceil(n)
    };
    let mut data = Vec::with_capacity(w as usize * h as usize * 4);
    for y in 0..h {
        for x in 0..w {
            let mut sum = [0_u64; 4];
            let mut count = 0;
            for sy in span(y, h, sh) {
                for sx in span(x, w, sw) {
                    let at = (sy * sw + sx) * 4;
                    for (s, &v) in sum.iter_mut().zip(&pixels.data()[at..at + 4]) {
                        *s += u64::from(v);
                    }
                    count += 1;
                }
            }
            // среднее байтов — байт
            #[allow(clippy::cast_possible_truncation)]
            data.extend(sum.map(|s| ((s + count / 2) / count) as u8));
        }
    }
    Pixels::new(w, h, data).expect("размер посчитан по той же картинке")
}

/// Картинка 1×1, которая всегда лежит в углу атласа и есть в каждом кадре: иначе её место
/// досталось бы другой, и раскладка после очистки стала бы непредсказуемой.
pub(crate) fn anchor() -> ImageData {
    image(Blob::new(Arc::new([0_u8; 4])), [1, 1])
}

/// Картинка во весь атлас: рядом с [`anchor`] места ей нет, и vello, прежде чем отказать,
/// выбрасывает всё старое. До загрузки пикселей не доходит, поэтому их и нет.
pub(crate) fn sweeper() -> ImageData {
    image(Blob::new(Arc::new([0_u8; 0])), [SIDE, SIDE])
}

fn image(data: Blob<u8>, [width, height]: [u32; 2]) -> ImageData {
    ImageData { data, format: ImageFormat::Rgba8, alpha_type: ImageAlphaType::AlphaPremultiplied, width, height }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn picture(w: u32, h: u32) -> Pixels {
        Pixels::new(w, h, [40, 80, 120, 255].repeat((w * h) as usize)).unwrap()
    }

    #[test]
    fn only_what_does_not_fit_is_reduced() {
        let (big, other, small) = (picture(5000, 5001), picture(5000, 5000), picture(64, 64));
        let mut atlas = Atlas::default();
        assert_eq!(atlas.fit(&[big.clone(), small.clone()]), [big.clone(), small.clone()]);
        let both = atlas.fit(&[big.clone(), other.clone(), small.clone()]);
        assert_eq!([both[0].width(), both[0].height()], [2500, 2500]);
        assert_eq!(both[0].data()[..4], [40, 80, 120, 255]);
        assert_eq!(both[1..], [other.clone(), small]);
        // копия живёт между кадрами
        assert_eq!(atlas.fit(&[big, other])[0], both[0]);
    }
}
