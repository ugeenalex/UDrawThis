//! Эффекты, которым нужны соседние пиксели: размытие и тень слоя.
//!
//! Буфер — RGBA8 с премультиплицированной альфой. Радиусы заданы в px документа и
//! переводятся в пиксели буфера по масштабу `to_doc`, поэтому при любом масштабе холста
//! и на экспорте размытие одинаковое. Гаусс приближён тремя проходами бокс-фильтра.

use kurbo::Affine;
use ud_model::EffectKind;

pub fn apply(kind: EffectKind, data: &mut [u8], width: u32, to_doc: Affine) {
    let w = width as usize;
    if w == 0 || data.len() < 4 {
        return;
    }
    let h = data.len() / 4 / w;
    // px документа в одном пикселе буфера
    let doc_per_px = to_doc.determinant().abs().sqrt().max(1e-9);
    let to_px = |v: f32| f64::from(v) / doc_per_px;
    // считаем только вокруг рисунка: буфер слоя обычно размером с экран, рисунок — меньше
    let Some(bb) = alpha_bounds(data, w, h) else { return };
    match kind {
        EffectKind::Blur { radius } => {
            let r = box_radius(to_px(radius) / 2.0);
            if r == 0 {
                return;
            }
            let area = bb.grow(3 * r as isize, 3 * r as isize, w, h);
            let mut region = area.copy_from(data, w, 4);
            blur(&mut region, area.w, area.h, 4, r);
            area.copy_to(&region, data, w, 4);
        }
        EffectKind::Shadow { color, opacity, angle, distance, blur: soft } => {
            let a = f64::from(angle).to_radians();
            let d = to_px(distance);
            #[allow(clippy::cast_possible_truncation)]
            let (dx, dy) = ((a.cos() * d).round() as isize, (a.sin() * d).round() as isize);
            let r = box_radius(to_px(soft) / 2.0);
            let spread = 3 * r as isize;
            // тень — силуэт, сдвинутый на смещение и размытый
            let shadow = bb.shifted(dx, dy, w, h).grow(spread, spread, w, h);
            if shadow.w == 0 || shadow.h == 0 {
                return;
            }
            let mut alpha = vec![0u8; shadow.w * shadow.h];
            for y in 0..shadow.h {
                let sy = (shadow.y + y) as isize - dy;
                if sy < 0 || sy >= h as isize {
                    continue;
                }
                for x in 0..shadow.w {
                    let sx = (shadow.x + x) as isize - dx;
                    if sx >= 0 && sx < w as isize {
                        alpha[y * shadow.w + x] = data[(sy as usize * w + sx as usize) * 4 + 3];
                    }
                }
            }
            if r > 0 {
                blur(&mut alpha, shadow.w, shadow.h, 1, r);
            }
            let [cr, cg, cb, ca] = color.to_rgba8();
            let k = f32::from(ca) / 255.0 * opacity / 100.0;
            // тень под слоем: результат = слой поверх тени
            for y in 0..shadow.h {
                let row = ((shadow.y + y) * w + shadow.x) * 4;
                for x in 0..shadow.w {
                    let s = f32::from(alpha[y * shadow.w + x]) / 255.0 * k;
                    if s <= 0.0 {
                        continue;
                    }
                    let px = &mut data[row + x * 4..row + x * 4 + 4];
                    let under = 1.0 - f32::from(px[3]) / 255.0;
                    let add = |v: u8, c: u8| {
                        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
                        let out = (f32::from(v) + f32::from(c) * s * under).round().min(255.0) as u8;
                        out
                    };
                    px[0] = add(px[0], cr);
                    px[1] = add(px[1], cg);
                    px[2] = add(px[2], cb);
                    px[3] = add(px[3], 255);
                }
            }
        }
        _ => {}
    }
}

/// Размытие фона (`backdrop-filter: blur()`): в буфере `under` — то, что под слоем, —
/// размывается часть под силуэтом слоя `layer` (тот же размер, без тени слоя). Сила маски нормирована по
/// самой плотной точке слоя: полупрозрачное «стекло» размывает фон полностью, сглаженные
/// края остаются мягкими. Сам слой потом рисуется поверх как обычно.
pub fn backdrop(under: &mut [u8], layer: &[u8], width: u32, radius: f32, to_doc: Affine) {
    let w = width as usize;
    if w == 0 || under.len() != layer.len() || layer.len() < 4 {
        return;
    }
    let h = layer.len() / 4 / w;
    let doc_per_px = to_doc.determinant().abs().sqrt().max(1e-9);
    let r = box_radius(f64::from(radius) / doc_per_px / 2.0);
    let Some(bb) = alpha_bounds(layer, w, h) else { return };
    if r == 0 {
        return;
    }
    let peak = (bb.y..bb.y + bb.h)
        .flat_map(|y| (bb.x..bb.x + bb.w).map(move |x| (y * w + x) * 4 + 3))
        .map(|i| layer[i])
        .max()
        .unwrap_or(0);
    if peak == 0 {
        return;
    }
    // размываем с запасом: края силуэта берут соседей за его пределами
    let area = bb.grow(3 * r as isize, 3 * r as isize, w, h);
    let mut blurred = area.copy_from(under, w, 4);
    blur(&mut blurred, area.w, area.h, 4, r);
    let k = 1.0 / f32::from(peak);
    for y in bb.y..bb.y + bb.h {
        for x in bb.x..bb.x + bb.w {
            let i = (y * w + x) * 4;
            let m = (f32::from(layer[i + 3]) * k).min(1.0);
            if m <= 0.0 {
                continue;
            }
            let j = ((y - area.y) * area.w + (x - area.x)) * 4;
            for c in 0..4 {
                let v = f32::from(under[i + c]) * (1.0 - m) + f32::from(blurred[j + c]) * m;
                #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
                let v = v.round().clamp(0.0, 255.0) as u8;
                under[i + c] = v;
            }
        }
    }
}

/// Прямоугольник пикселей буфера.
#[derive(Clone, Copy, Debug)]
struct Area {
    x: usize,
    y: usize,
    w: usize,
    h: usize,
}

impl Area {
    /// Шире на `gx`, `gy` с каждой стороны, в пределах буфера `bw`×`bh`.
    fn grow(self, gx: isize, gy: isize, bw: usize, bh: usize) -> Self {
        let x0 = (self.x as isize - gx).max(0) as usize;
        let y0 = (self.y as isize - gy).max(0) as usize;
        let x1 = ((self.x + self.w) as isize + gx).clamp(0, bw as isize) as usize;
        let y1 = ((self.y + self.h) as isize + gy).clamp(0, bh as isize) as usize;
        Self { x: x0, y: y0, w: x1.saturating_sub(x0), h: y1.saturating_sub(y0) }
    }

    /// Сдвинутый на `dx`, `dy`, обрезанный буфером.
    fn shifted(self, dx: isize, dy: isize, bw: usize, bh: usize) -> Self {
        let x0 = (self.x as isize + dx).clamp(0, bw as isize) as usize;
        let y0 = (self.y as isize + dy).clamp(0, bh as isize) as usize;
        let x1 = ((self.x + self.w) as isize + dx).clamp(0, bw as isize) as usize;
        let y1 = ((self.y + self.h) as isize + dy).clamp(0, bh as isize) as usize;
        Self { x: x0, y: y0, w: x1.saturating_sub(x0), h: y1.saturating_sub(y0) }
    }

    fn copy_from(self, data: &[u8], bw: usize, ch: usize) -> Vec<u8> {
        let mut out = Vec::with_capacity(self.w * self.h * ch);
        for y in self.y..self.y + self.h {
            let start = (y * bw + self.x) * ch;
            out.extend_from_slice(&data[start..start + self.w * ch]);
        }
        out
    }

    fn copy_to(self, region: &[u8], data: &mut [u8], bw: usize, ch: usize) {
        for y in 0..self.h {
            let start = ((self.y + y) * bw + self.x) * ch;
            data[start..start + self.w * ch].copy_from_slice(&region[y * self.w * ch..(y + 1) * self.w * ch]);
        }
    }
}

/// Габариты непрозрачных пикселей; `None` — слой пуст.
fn alpha_bounds(data: &[u8], w: usize, h: usize) -> Option<Area> {
    let (mut x0, mut y0, mut x1, mut y1) = (w, h, 0, 0);
    for y in 0..h {
        let row = &data[y * w * 4..(y + 1) * w * 4];
        let Some(first) = row.as_chunks::<4>().0.iter().position(|p| p[3] != 0) else { continue };
        let last = row.as_chunks::<4>().0.iter().rposition(|p| p[3] != 0).unwrap_or(first);
        x0 = x0.min(first);
        x1 = x1.max(last + 1);
        y0 = y0.min(y);
        y1 = y + 1;
    }
    (x1 > x0).then(|| Area { x: x0, y: y0, w: x1 - x0, h: y1 - y0 })
}

/// Радиус бокс-фильтра для трёх проходов, дающих гаусс с `sigma` (как в UKeyAnimate).
fn box_radius(sigma: f64) -> usize {
    if sigma < 0.3 {
        return 0;
    }
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let r = (((4.0 * sigma * sigma + 1.0).sqrt() - 1.0) / 2.0).round() as usize;
    r.max(1)
}

/// Три прохода бокс-фильтра радиуса `r` по буферу `w`×`h` с `ch` каналами на пиксель;
/// за краем — 0. Все каналы — за один проход, вертикальный — построчно (по памяти подряд).
fn blur(data: &mut [u8], w: usize, h: usize, ch: usize, r: usize) {
    let mut tmp = vec![0u8; data.len()];
    let window = (2 * r + 1) as u32;
    let half = window / 2;
    let mut sums = vec![0u32; w.max(h) * ch];
    for _ in 0..3 {
        // по строкам: data → tmp
        for y in 0..h {
            let row = &data[y * w * ch..(y + 1) * w * ch];
            let out = &mut tmp[y * w * ch..(y + 1) * w * ch];
            let sum = &mut sums[..ch];
            sum.fill(0);
            for x in 0..=r.min(w - 1) {
                for c in 0..ch {
                    sum[c] += u32::from(row[x * ch + c]);
                }
            }
            for x in 0..w {
                for c in 0..ch {
                    #[allow(clippy::cast_possible_truncation)]
                    let v = ((sum[c] + half) / window) as u8;
                    out[x * ch + c] = v;
                }
                if x + r + 1 < w {
                    for c in 0..ch {
                        sum[c] += u32::from(row[(x + r + 1) * ch + c]);
                    }
                }
                if x >= r {
                    for c in 0..ch {
                        sum[c] -= u32::from(row[(x - r) * ch + c]);
                    }
                }
            }
        }
        // по столбцам: tmp → data, суммы — по всей строке сразу
        let line = w * ch;
        let sum = &mut sums[..line];
        sum.fill(0);
        for y in 0..=r.min(h - 1) {
            for (s, &v) in sum.iter_mut().zip(&tmp[y * line..(y + 1) * line]) {
                *s += u32::from(v);
            }
        }
        for y in 0..h {
            for (o, &s) in data[y * line..(y + 1) * line].iter_mut().zip(sum.iter()) {
                #[allow(clippy::cast_possible_truncation)]
                let v = ((s + half) / window) as u8;
                *o = v;
            }
            if y + r + 1 < h {
                for (s, &v) in sum.iter_mut().zip(&tmp[(y + r + 1) * line..(y + r + 2) * line]) {
                    *s += u32::from(v);
                }
            }
            if y >= r {
                for (s, &v) in sum.iter_mut().zip(&tmp[(y - r) * line..(y - r + 1) * line]) {
                    *s -= u32::from(v);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ud_model::Rgba;

    /// Буфер 20×20 с непрозрачным белым квадратом 6×6 в центре.
    fn square() -> Vec<u8> {
        let mut data = vec![0u8; 20 * 20 * 4];
        for y in 7..13 {
            for x in 7..13 {
                data[(y * 20 + x) * 4..][..4].copy_from_slice(&[255, 255, 255, 255]);
            }
        }
        data
    }

    #[test]
    fn blur_spreads_and_keeps_total() {
        let mut data = square();
        let before: u32 = data.iter().skip(3).step_by(4).map(|&a| u32::from(a)).sum();
        apply(EffectKind::Blur { radius: 4.0 }, &mut data, 20, Affine::IDENTITY);
        let after: u32 = data.iter().skip(3).step_by(4).map(|&a| u32::from(a)).sum();
        assert!(data[(10 * 20 + 4) * 4 + 3] > 0, "край размыт наружу");
        assert!(data[(10 * 20 + 10) * 4 + 3] < 255, "середина стала мягче");
        assert!(before.abs_diff(after) < before / 20, "{before} vs {after}");
        // при масштабе 2× (документ мельче пикселя) радиус в пикселях вдвое больше
        let mut zoomed = square();
        apply(EffectKind::Blur { radius: 2.0 }, &mut zoomed, 20, Affine::scale(0.5));
        assert_eq!(zoomed, data);
    }

    #[test]
    fn shadow_goes_under_and_is_offset() {
        let mut data = square();
        let shadow = EffectKind::Shadow { color: Rgba::BLACK, opacity: 100.0, angle: 0.0, distance: 4.0, blur: 0.0 };
        apply(shadow, &mut data, 20, Affine::IDENTITY);
        // справа от квадрата — чёрная тень, сам квадрат белый
        assert_eq!(&data[(10 * 20 + 15) * 4..][..4], &[0, 0, 0, 255]);
        assert_eq!(&data[(10 * 20 + 10) * 4..][..4], &[255, 255, 255, 255]);
        // слева тени нет
        assert_eq!(data[(10 * 20 + 5) * 4 + 3], 0);
    }

    #[test]
    fn backdrop_blurs_only_under_layer() {
        // фон — вертикальная граница чёрное/белое, слой — квадрат 8×8 у границы
        let (w, h) = (20usize, 20usize);
        let mut under = vec![0u8; w * h * 4];
        for y in 0..h {
            for x in 10..w {
                under[(y * w + x) * 4..][..4].copy_from_slice(&[255, 255, 255, 255]);
            }
            for x in 0..10 {
                under[(y * w + x) * 4 + 3] = 255;
            }
        }
        let mut layer = vec![0u8; w * h * 4];
        for y in 6..14 {
            for x in 6..14 {
                layer[(y * w + x) * 4 + 3] = 80;
            }
        }
        let before = under.clone();
        backdrop(&mut under, &layer, w as u32, 4.0, Affine::IDENTITY);
        let px = |b: &[u8], x: usize, y: usize| b[(y * w + x) * 4];
        assert!(px(&under, 9, 10) > 0 && px(&under, 10, 10) < 255, "edge under the layer is blurred");
        assert_eq!(px(&under, 9, 2), px(&before, 9, 2), "outside the layer stays sharp");
    }
}
