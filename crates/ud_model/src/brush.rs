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
}

impl BrushKind {
    #[must_use]
    pub const fn label(&self) -> &'static str {
        match self {
            Self::Profile { .. } => "Профильная",
            Self::Calligraphic { .. } => "Каллиграфическая",
        }
    }

    #[must_use]
    pub const fn default_profile() -> Self {
        Self::Profile { taper_start: 0.25, taper_end: 0.35, taper_min: 0.0 }
    }

    #[must_use]
    pub const fn default_calligraphic() -> Self {
        Self::Calligraphic { angle: 45.0, roundness: 0.2 }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct BrushDef {
    pub name: String,
    pub kind: BrushKind,
}

impl BrushDef {
    /// Кисти нового документа.
    #[must_use]
    pub fn defaults() -> Vec<Self> {
        Self::defaults_named("Сужение", "Каллиграфия")
    }

    /// Кисти нового документа с именами на языке интерфейса.
    #[must_use]
    pub fn defaults_named(profile: &str, calligraphic: &str) -> Vec<Self> {
        vec![
            Self { name: profile.into(), kind: BrushKind::default_profile() },
            Self { name: calligraphic.into(), kind: BrushKind::default_calligraphic() },
        ]
    }
}
