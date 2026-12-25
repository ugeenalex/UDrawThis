use crate::ImageId;
use serde::{Deserialize, Serialize};
use std::fmt;

/// Ключ кисти в документе.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(transparent)]
pub struct BrushId(u64);

impl BrushId {
    pub(crate) const fn from_raw(raw: u64) -> Self {
        Self(raw)
    }

    #[must_use]
    pub const fn raw(self) -> u64 {
        self.0
    }
}

impl fmt::Display for BrushId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "кисть #{}", self.0)
    }
}

/// Как картинка текстурной кисти ложится на путь.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum TextureFlow {
    /// Прямые оттиски с интервалом. По умолчанию — для файлов, где укладки ещё не было.
    #[default]
    Stamps,
    /// Лента: концы картинки на концах пути, середина повторяется.
    Stroke,
    /// Лента: картинка повторяется целиком.
    Pattern,
    /// Лента: одна картинка на весь путь.
    Stretch,
}

/// Как кисть строит контур вдоль пути. Ширина берётся из обводки фигуры.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum BrushKind {
    /// Ширина меняется вдоль длины пути: сужения на концах.
    Profile {
        /// Доля длины пути, на которой ширина растёт от `taper_min` до полной (0..=0.5).
        taper_start: f32,
        taper_end: f32,
        /// Относительная ширина на самых концах (0..=1).
        taper_min: f32,
    },
    /// Эллиптическое перо под углом: ширина зависит от направления штриха.
    Calligraphic {
        /// Угол пера в градусах.
        angle: f32,
        /// Отношение малой оси пера к большой (0.05..=1).
        roundness: f32,
    },
    /// Текстурная кисть: картинка ложится вдоль пути, её высота равна ширине обводки.
    Stamp {
        image: ImageId,
        #[serde(default)]
        flow: TextureFlow,
        /// Штампы: шаг между штампами в долях ширины (0.05..=4).
        spacing: f32,
        /// Штампы: поворачивать по направлению пути.
        rotate: bool,
        /// Красить картинку цветом обводки (картинка служит маской).
        tint: bool,
    },
}

impl BrushKind {
    #[must_use]
    pub const fn label(&self) -> &'static str {
        match self {
            Self::Profile { .. } => "Профильная",
            Self::Calligraphic { .. } => "Каллиграфическая",
            Self::Stamp { .. } => "Текстурная",
        }
    }

    #[must_use]
    pub const fn default_profile() -> Self {
        Self::Profile { taper_start: 0.25, taper_end: 0.35, taper_min: 0.0 }
    }

    /// Кисть из картинки `size`: вытянутая — мазок и гнётся вдоль пути, остальные — штампы.
    #[must_use]
    pub const fn default_stamp(image: ImageId, size: (u32, u32)) -> Self {
        let flow = if size.0 * 2 >= size.1 * 3 { TextureFlow::Stroke } else { TextureFlow::Stamps };
        Self::Stamp { image, flow, spacing: 0.25, rotate: true, tint: true }
    }

    /// Картинка текстурной кисти.
    #[must_use]
    pub const fn image(&self) -> Option<ImageId> {
        match self {
            Self::Stamp { image, .. } => Some(*image),
            Self::Profile { .. } | Self::Calligraphic { .. } => None,
        }
    }

    #[must_use]
    pub const fn default_calligraphic() -> Self {
        Self::Calligraphic { angle: 45.0, roundness: 0.2 }
    }
}

/// Папка в списке кистей. Удалённая кисть остаётся в `brushes`: отмена вернёт её на место.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BrushFolder {
    pub name: String,
    pub open: bool,
    pub brushes: Vec<BrushId>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct BrushDef {
    pub name: String,
    pub kind: BrushKind,
    /// Одинаков у кисти библиотеки и её копий в документах: ключ [`BrushId`] у каждого
    /// документа свой. 0 — кисть из файла, сделанного до библиотеки.
    #[serde(default)]
    pub uid: u64,
    /// Отмечена звездой в библиотеке: стоит выше остальных. Копиям в документах не нужна.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub starred: bool,
}

impl BrushDef {
    #[must_use]
    pub fn new(name: impl Into<String>, kind: BrushKind) -> Self {
        Self { name: name.into(), kind, uid: 0, starred: false }
    }

    /// Та же кисть, но с картинкой `image` (документа, куда её переносят).
    #[must_use]
    pub fn with_image(mut self, image: ImageId) -> Self {
        if let BrushKind::Stamp { image: slot, .. } = &mut self.kind {
            *slot = image;
        }
        self
    }

    /// Кисти нового документа.
    #[must_use]
    pub fn defaults() -> Vec<Self> {
        Self::defaults_named("Сужение", "Каллиграфия")
    }

    /// Кисти нового документа с именами на языке интерфейса.
    #[must_use]
    pub fn defaults_named(profile: &str, calligraphic: &str) -> Vec<Self> {
        vec![
            Self::new(profile, BrushKind::default_profile()),
            Self::new(calligraphic, BrushKind::default_calligraphic()),
        ]
    }
}
