//! Растровые картинки документа: исходный файл и декодированные пиксели.
//!
//! Модель не декодирует файлы сама (нет зависимости от кодеков): картинку
//! собирает `ud_io`, а документ только хранит её под ключом [`ImageId`].

use serde::{Deserialize, Serialize};
use std::fmt;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, OnceLock};

/// Ключ картинки в документе (общий счётчик ключей с узлами и кистями).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(transparent)]
pub struct ImageId(u64);

impl ImageId {
    pub(crate) const fn from_raw(raw: u64) -> Self {
        Self(raw)
    }

    #[must_use]
    pub const fn raw(self) -> u64 {
        self.0
    }
}

impl fmt::Display for ImageId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "картинка #{}", self.0)
    }
}

/// Старший бит отделяет наши ключи от счётчика `peniko::Blob`, если они встретятся в одном кэше.
static PIXELS_KEY: AtomicU64 = AtomicU64::new(1 << 63);

/// Пиксели RGBA8 с премультиплицированной альфой. Клонирование дешёвое:
/// буфер общий, а `key` у клона тот же — по нему GPU-бэкенд кэширует текстуру.
#[derive(Clone, PartialEq, Eq)]
pub struct Pixels {
    width: u32,
    height: u32,
    data: Arc<Vec<u8>>,
    key: u64,
    /// Рельеф картинки ([`Self::relief`]); общий у всех клонов.
    relief: Arc<OnceLock<Pixels>>,
}

impl fmt::Debug for Pixels {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Pixels({}×{}, key {})", self.width, self.height, self.key)
    }
}

impl Pixels {
    /// `None`, если размер буфера не совпадает с `width × height × 4` или картинка пустая.
    #[must_use]
    pub fn new(width: u32, height: u32, data: Vec<u8>) -> Option<Self> {
        let expected = (width as usize).checked_mul(height as usize)?.checked_mul(4)?;
        (width > 0 && height > 0 && data.len() == expected).then(|| Self {
            width,
            height,
            data: Arc::new(data),
            key: PIXELS_KEY.fetch_add(1, Ordering::Relaxed),
            relief: Arc::default(),
        })
    }

    #[must_use]
    pub const fn width(&self) -> u32 {
        self.width
    }

    #[must_use]
    pub const fn height(&self) -> u32 {
        self.height
    }

    #[must_use]
    pub fn data(&self) -> &[u8] {
        &self.data
    }

    /// Общий буфер для бэкендов, которые держат ссылку на данные (vello).
    #[must_use]
    pub fn shared(&self) -> Arc<Vec<u8>> {
        Arc::clone(&self.data)
    }

    /// Глобально уникальный ключ содержимого.
    #[must_use]
    pub const fn key(&self) -> u64 {
        self.key
    }

    /// Копия, где цвет каждого пикселя заменён на `rgb`, а альфа умножена на `alpha`
    /// (тонирование штампа текстурной кисти цветом обводки).
    #[must_use]
    pub fn tinted(&self, rgb: [f32; 3], alpha: f32) -> Self {
        let mut data = Vec::with_capacity(self.data.len());
        for px in self.data.as_chunks::<4>().0 {
            let a = f32::from(px[3]) / 255.0 * alpha.clamp(0.0, 1.0);
            // Значения уже в 0..=255, приведение безопасно.
            #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
            let q = |v: f32| (v.clamp(0.0, 1.0) * a * 255.0).round() as u8;
            #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
            let qa = (a * 255.0).round() as u8;
            data.extend_from_slice(&[q(rgb[0]), q(rgb[1]), q(rgb[2]), qa]);
        }
        Self::new(self.width, self.height, data).expect("тот же размер, что у исходника")
    }

    /// Рисунок картинки светотенью — прозрачные свет и тень, которые кладутся поверх любого
    /// цвета: светлое место осветляет его, тёмное — затемняет, прозрачное считается белым.
    /// В среднем цвет сохраняется, контраст растянут до белого и чёрного у любой картинки;
    /// слабее рисунок делает непрозрачность. От цвета рельеф не зависит, поэтому считается
    /// один раз на картинку.
    #[must_use]
    pub fn relief(&self) -> &Self {
        self.relief.get_or_init(|| self.build_relief())
    }

    fn build_relief(&self) -> Self {
        /// Почти ровную картинку растягивать сильнее нельзя: проступит шум сжатия.
        const MAX_GAIN: f32 = 6.0;
        let value = |px: &[u8; 4]| {
            let [r, g, b, a] = px.map(u32::from);
            // яркость Rec. 709 в целых; сумма не больше 255 · 1024
            #[allow(clippy::cast_possible_truncation)]
            let v = ((218 * r + 732 * g + 74 * b) >> 10) as u8;
            // цвет премультиплицирован, белый фон добавляет 255 − α
            #[allow(clippy::cast_possible_truncation)]
            v.saturating_add((255 - a) as u8)
        };
        let pixels = self.data.as_chunks::<4>().0;
        let mut counts = [0_u32; 256];
        for px in pixels {
            counts[usize::from(value(px))] += 1;
        }
        // Счётчики — до десятков миллионов, точности f64 хватает.
        #[allow(clippy::cast_possible_truncation, clippy::cast_precision_loss)]
        let mean = {
            let sum: f64 = counts.iter().enumerate().map(|(v, &n)| v as f64 * f64::from(n)).sum();
            (sum / pixels.len().max(1) as f64 / 255.0) as f32
        };
        #[allow(clippy::cast_precision_loss)]
        let level = |v: usize| v as f32 / 255.0 - mean;
        // размах без 2 % самых крайних точек
        let mut order: Vec<usize> = (0..256).collect();
        order.sort_by(|&a, &b| level(b).abs().total_cmp(&level(a).abs()));
        let mut rest = pixels.len() / 50;
        let edge = order.into_iter().find(|&v| {
            let n = counts[v] as usize;
            let found = n > rest;
            rest = rest.saturating_sub(n);
            found
        });
        let gain = (1.0 / edge.map_or(1.0, |v| level(v).abs()).max(1e-3)).min(MAX_GAIN);
        let lut: Vec<[u8; 4]> = (0..256)
            .map(|v| {
                let d = (level(v) * gain).clamp(-1.0, 1.0);
                // Значение в 0..=255.
                #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
                let a = (d.abs() * 255.0).round() as u8;
                let c = if d > 0.0 { a } else { 0 };
                [c, c, c, a]
            })
            .collect();
        let data = pixels.iter().flat_map(|px| lut[usize::from(value(px))]).collect();
        Self::new(self.width, self.height, data).expect("тот же размер, что у исходника")
    }
}

/// Картинка документа. Пиксели и файл не попадают в RON: `ud_io` пишет файл
/// отдельной записью архива и при загрузке декодирует его заново.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ImageAsset {
    pub name: String,
    /// Исходный файл (PNG или JPEG).
    #[serde(skip)]
    pub source: Arc<[u8]>,
    /// Расширение исходного файла без точки: `png` или `jpg`.
    pub format: String,
    #[serde(skip)]
    pub pixels: Option<Pixels>,
}

impl ImageAsset {
    #[must_use]
    pub fn new(name: impl Into<String>, format: impl Into<String>, source: Arc<[u8]>, pixels: Pixels) -> Self {
        Self { name: name.into(), source, format: format.into(), pixels: Some(pixels) }
    }

    /// Размер в пикселях (0×0, пока картинка не декодирована).
    #[must_use]
    pub fn size(&self) -> (u32, u32) {
        self.pixels.as_ref().map_or((0, 0), |p| (p.width(), p.height()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pixels_check_size_and_keep_key_on_clone() {
        assert!(Pixels::new(2, 2, vec![0; 15]).is_none());
        let a = Pixels::new(1, 1, vec![255, 255, 255, 255]).unwrap();
        let b = Pixels::new(1, 1, vec![255, 255, 255, 255]).unwrap();
        assert_ne!(a.key(), b.key());
        assert_eq!(a.clone().key(), a.key());
    }

    #[test]
    fn relief_keeps_the_colour_on_average_and_stretches_contrast() {
        // слабая рябь вокруг серого: тень и свет поровну
        let data = [120, 136].into_iter().flat_map(|v| [v, v, v, 255]).collect();
        let px = Pixels::new(2, 1, data).unwrap();
        let [dark, light] = [0, 4].map(|i| <[u8; 4]>::try_from(&px.relief().data()[i..i + 4]).unwrap());
        assert_eq!((dark[0], light[0]), (0, light[3]), "тень чёрная, свет белый: {dark:?} {light:?}");
        assert!(dark[3] > 35 && dark[3].abs_diff(light[3]) < 4, "{dark:?} {light:?}");
        assert_eq!(px.clone().relief().key(), px.relief().key(), "один на все клоны");
        // чёрный отпечаток на прозрачном: краска темнее, пустое место светлее
        let print = Pixels::new(2, 1, vec![0, 0, 0, 255, 0, 0, 0, 0]).unwrap();
        assert_eq!(print.relief().data(), &[0, 0, 0, 255, 255, 255, 255, 255]);
    }

    #[test]
    fn tint_keeps_alpha_and_premultiplies() {
        let px = Pixels::new(1, 1, vec![10, 20, 30, 128]).unwrap();
        let t = px.tinted([1.0, 0.0, 0.0], 1.0);
        assert_eq!(t.data(), &[128, 0, 0, 128]);
    }
}
