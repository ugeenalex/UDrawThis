use serde::{Deserialize, Serialize};

use crate::{FORMAT_VERSION, PartId, SlotVec};

pub type Vec2 = [f32; 2];
pub type Rgb = [u8; 3];

/// Корень файла `.ukey`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Project {
    pub version: u32,
    pub fps: u32,
    #[serde(default)]
    pub canvas: Canvas,
    #[serde(default = "default_true")]
    pub export_canvas: bool,
    #[serde(default)]
    pub guides: Guides,
    #[serde(default)]
    pub export_dir: Option<String>,
    #[serde(default)]
    pub export_layout: ExportLayout,
    pub rig: Rig,
}

impl Project {
    /// Пустой проект с холстом заданного размера.
    pub fn new(fps: u32, canvas: Canvas) -> Self {
        Self {
            version: FORMAT_VERSION,
            fps,
            canvas,
            export_canvas: true,
            guides: Guides::default(),
            export_dir: None,
            export_layout: ExportLayout::default(),
            rig: Rig::default(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Canvas {
    pub width: u32,
    pub height: u32,
    /// Положение мировой точки (0,0) внутри холста. Левый верхний угол холста в мире = `-origin`.
    pub origin: Vec2,
}

impl Default for Canvas {
    fn default() -> Self {
        Self {
            width: 256,
            height: 256,
            origin: [128.0, 224.0],
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Guides {
    #[serde(default)]
    pub vertical: Vec<f32>,
    #[serde(default)]
    pub horizontal: Vec<f32>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum ExportLayout {
    #[default]
    SpriteSheet,
    Frames,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Rig {
    pub parts: SlotVec<Part>,
    pub roots: Vec<PartId>,
    pub states: Vec<State>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Part {
    pub name: String,
    pub parent: Option<PartId>,
    pub children: Vec<PartId>,
    /// Путь к PNG; `None` — группа без картинки.
    pub sprite: Option<String>,
    /// Точка вращения в пикселях изображения.
    pub pivot: Vec2,
    pub base: Transform,
    pub z: i32,
    pub visible: bool,
    #[serde(default)]
    pub color: Option<Rgb>,
    #[serde(default)]
    pub locked: bool,
    #[serde(default)]
    pub collapsed: bool,
    #[serde(default)]
    pub effect: Effect,
}

/// Трансформация части: `M = T(pos) · R(rot) · S(scale) · T(−pivot)`.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Transform {
    pub pos: Vec2,
    pub rot: f32,
    pub scale: Vec2,
}

impl Default for Transform {
    fn default() -> Self {
        Self {
            pos: [0.0, 0.0],
            rot: 0.0,
            scale: [1.0, 1.0],
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct State {
    pub name: String,
    pub length: u32,
    pub looped: bool,
    #[serde(default)]
    pub overrides: SlotVec<Override>,
    #[serde(default)]
    pub tracks: SlotVec<PartTracks>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Override {
    pub sprite: Option<String>,
    pub visible: Option<bool>,
    pub z: Option<i32>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct PartTracks {
    #[serde(default)]
    pub pos: Track<Vec2>,
    #[serde(default)]
    pub rot: Track<f32>,
    #[serde(default)]
    pub scale: Track<Vec2>,
    #[serde(default)]
    pub fx: Track<FxOffset>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Track<T> {
    pub keys: Vec<Key<T>>,
}

impl<T> Default for Track<T> {
    fn default() -> Self {
        Self { keys: Vec::new() }
    }
}

/// Ключ анимации. Значение — смещение от эталона, а не абсолютная величина.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Key<T> {
    pub frame: u32,
    pub value: T,
    pub easing: Easing,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Easing {
    #[default]
    Linear,
    EaseIn,
    EaseOut,
    EaseInOut,
    Step,
}

impl Easing {
    /// Кривая участка от ключа до следующего, `t ∈ [0, 1]`.
    pub fn apply(self, t: f32) -> f32 {
        match self {
            Self::Linear => t,
            Self::EaseIn => t * t,
            Self::EaseOut => 1.0 - (1.0 - t) * (1.0 - t),
            Self::EaseInOut => t * t * (3.0 - 2.0 * t),
            Self::Step => 0.0,
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
pub struct FxOffset {
    pub alpha: f32,
    pub brightness: f32,
    pub tint_amount: f32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Effect {
    pub alpha_on: bool,
    pub brightness_on: bool,
    pub tint_on: bool,
    pub alpha: f32,
    pub brightness: f32,
    pub tint: Rgb,
    pub tint_amount: f32,
    pub gradient: GradientMask,
}

impl Default for Effect {
    fn default() -> Self {
        Self {
            alpha_on: false,
            brightness_on: false,
            tint_on: false,
            alpha: 1.0,
            brightness: 0.0,
            tint: [255, 80, 80],
            tint_amount: 0.0,
            gradient: GradientMask::default(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct GradientMask {
    pub on: bool,
    pub from: Vec2,
    pub to: Vec2,
    pub affect_children: bool,
}

impl Default for GradientMask {
    fn default() -> Self {
        Self {
            on: false,
            from: [0.0, 0.0],
            to: [0.0, 50.0],
            affect_children: false,
        }
    }
}

const fn default_true() -> bool {
    true
}
