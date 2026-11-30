use egui::{Pos2, Vec2};
use kurbo::{Affine, Point, Rect};

/// Пан и зум холста. Координаты экрана — точки egui относительно левого верхнего угла вьюпорта.
#[derive(Debug, Clone, Copy)]
pub struct Viewport {
    /// Положение точки документа (0,0) на экране.
    pub pan: Vec2,
    pub zoom: f64,
}

impl Default for Viewport {
    fn default() -> Self {
        Self {
            pan: Vec2::ZERO,
            zoom: 1.0,
        }
    }
}

impl Viewport {
    pub const MIN_ZOOM: f64 = 0.02;
    pub const MAX_ZOOM: f64 = 64.0;

    /// Документ → точки экрана.
    pub fn doc_to_screen(self) -> Affine {
        Affine::translate((f64::from(self.pan.x), f64::from(self.pan.y))) * Affine::scale(self.zoom)
    }

    pub fn screen_to_doc(&self, local: Vec2) -> Point {
        self.doc_to_screen().inverse() * Point::new(f64::from(local.x), f64::from(local.y))
    }

    /// Зум с сохранением точки документа под курсором.
    pub fn zoom_at(&mut self, local: Vec2, factor: f64) {
        let anchor = self.screen_to_doc(local);
        self.zoom = (self.zoom * factor).clamp(Self::MIN_ZOOM, Self::MAX_ZOOM);
        let moved = self.doc_to_screen() * anchor;
        self.pan += local - Vec2::new(moved.x as f32, moved.y as f32);
    }

    /// Вписывает прямоугольник документа в вьюпорт с полями.
    pub fn fit(&mut self, content: Rect, size: Vec2) {
        const MARGIN: f32 = 32.0;
        let avail = (size - Vec2::splat(2.0 * MARGIN)).max(Vec2::splat(1.0));
        let zoom =
            (f64::from(avail.x) / content.width()).min(f64::from(avail.y) / content.height());
        self.zoom = zoom.clamp(Self::MIN_ZOOM, Self::MAX_ZOOM);
        let center = content.center();
        self.pan =
            size / 2.0 - Vec2::new((center.x * self.zoom) as f32, (center.y * self.zoom) as f32);
    }

    /// 100 % с сохранением центра вьюпорта.
    pub fn actual_size(&mut self, size: Vec2) {
        let center = (size / 2.0).to_pos2();
        self.zoom_at(center.to_vec2(), 1.0 / self.zoom);
    }

    pub fn local(rect_min: Pos2, pos: Pos2) -> Vec2 {
        pos - rect_min
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn zoom_keeps_anchor_under_cursor() {
        let mut vp = Viewport {
            pan: Vec2::new(40.0, 25.0),
            zoom: 1.5,
        };
        let cursor = Vec2::new(300.0, 200.0);
        let before = vp.screen_to_doc(cursor);
        vp.zoom_at(cursor, 2.0);
        let after = vp.screen_to_doc(cursor);
        assert!(before.distance(after) < 1e-3);
        assert!((vp.zoom - 3.0).abs() < 1e-9);
    }

    #[test]
    fn fit_centers_content() {
        let mut vp = Viewport::default();
        vp.fit(Rect::new(0.0, 0.0, 100.0, 50.0), Vec2::new(264.0, 164.0));
        assert!((vp.zoom - 2.0).abs() < 1e-9);
        let center = vp.doc_to_screen() * Point::new(50.0, 25.0);
        assert!((center.x - 132.0).abs() < 1e-3 && (center.y - 82.0).abs() < 1e-3);
    }
}
