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
    match kind {
        EffectKind::Blur { radius } => {
            let r = box_radius(to_px(radius) / 2.0);
            if r > 0 {
                for c in 0..4 {
                    blur_channel(data, w, h, c, 4, r);
                }
            }
        }
        EffectKind::Shadow { color, opacity, angle, distance, blur } => {
            let a = f64::from(angle).to_radians();
            let d = to_px(distance);
            #[allow(clippy::cast_possible_truncation)]
            let (dx, dy) = ((a.cos() * d).round() as isize, (a.sin() * d).round() as isize);
            // силуэт: альфа слоя, сдвинутая на смещение
            let mut alpha = vec![0u8; w * h];
            for y in 0..h {
                let sy = y as isize - dy;
                if sy < 0 || sy >= h as isize {
                    continue;
                }
                for x in 0..w {
                    let sx = x as isize - dx;
                    if sx >= 0 && sx < w as isize {
                        alpha[y * w + x] = data[(sy as usize * w + sx as usize) * 4 + 3];
                    }
                }
            }
            let r = box_radius(to_px(blur) / 2.0);
            if r > 0 {
                blur_channel(&mut alpha, w, h, 0, 1, r);
            }
            let [cr, cg, cb, ca] = color.to_rgba8();
            let k = f32::from(ca) / 255.0 * opacity / 100.0;
            // тень под слоем: результат = слой поверх тени
            for (px, &sa) in data.as_chunks_mut::<4>().0.iter_mut().zip(&alpha) {
                let s = f32::from(sa) / 255.0 * k;
                if s <= 0.0 {
                    continue;
                }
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
        _ => {}
    }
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

/// Три прохода бокс-фильтра по строкам и столбцам канала `c` (шаг `stride` байт); за краем — 0.
fn blur_channel(data: &mut [u8], w: usize, h: usize, c: usize, stride: usize, r: usize) {
    let mut line = Vec::new();
    let mut out = Vec::new();
    for _ in 0..3 {
        for y in 0..h {
            line.clear();
            line.extend((0..w).map(|x| data[(y * w + x) * stride + c]));
            box_line(&line, r, &mut out);
            for (x, &v) in out.iter().enumerate() {
                data[(y * w + x) * stride + c] = v;
            }
        }
        for x in 0..w {
            line.clear();
            line.extend((0..h).map(|y| data[(y * w + x) * stride + c]));
            box_line(&line, r, &mut out);
            for (y, &v) in out.iter().enumerate() {
                data[(y * w + x) * stride + c] = v;
            }
        }
    }
}

/// Скользящее среднее окна `2r + 1`.
fn box_line(src: &[u8], r: usize, out: &mut Vec<u8>) {
    let n = src.len();
    out.clear();
    out.resize(n, 0);
    let window = (2 * r + 1) as u32;
    let mut sum: u32 = src.iter().take(r + 1).map(|&v| u32::from(v)).sum();
    for i in 0..n {
        #[allow(clippy::cast_possible_truncation)]
        let v = ((sum + window / 2) / window) as u8;
        out[i] = v;
        if i + r + 1 < n {
            sum += u32::from(src[i + r + 1]);
        }
        if i >= r {
            sum -= u32::from(src[i - r]);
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
}
