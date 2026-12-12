//! Нажим пера читается только на Linux (XInput2); здесь всегда 1.0.

#[derive(Clone, Debug, Default)]
pub struct Tablet;

impl Tablet {
    #[must_use]
    pub fn start(_cc: &eframe::CreationContext<'_>) -> Self {
        Self
    }

    #[must_use]
    pub const fn pen_active(&self) -> bool {
        false
    }

    #[must_use]
    pub const fn idle_check() -> std::time::Duration {
        std::time::Duration::from_millis(700)
    }

    #[must_use]
    pub fn pressure_at(&self, _pos_px: [f32; 2]) -> f32 {
        1.0
    }
}
