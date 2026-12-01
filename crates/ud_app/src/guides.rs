//! Линейки и направляющие холста, привязка к ним — как в UKeyAnimate
//! (`panels/guides.rs`): из линейки вытягивается новая направляющая,
//! направляющую тянут, отпускание над линейкой или вне холста её удаляет.

use crate::canvas::View;
use crate::theme;
use eframe::egui::{self, CursorIcon, Pos2, Rect, Stroke, Vec2};
use kurbo::Point;
use serde::{Deserialize, Serialize};
use ud_model::{Canvas, Guides};

/// Толщина линейки, экранные точки.
pub const RULER: f32 = 22.0;
/// Радиус захвата направляющей, экранные точки.
const GRAB: f32 = 4.0;
/// Радиус привязки, экранные точки.
const SNAP_PX: f64 = 7.0;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Axis {
    /// Вертикальная линия (координата X).
    Vertical,
    /// Горизонтальная линия (координата Y).
    Horizontal,
}

impl Axis {
    #[must_use]
    pub const fn cursor(self) -> CursorIcon {
        match self {
            Self::Vertical => CursorIcon::ResizeHorizontal,
            Self::Horizontal => CursorIcon::ResizeVertical,
        }
    }

    const fn coord(self, p: Point) -> f64 {
        match self {
            Self::Vertical => p.x,
            Self::Horizontal => p.y,
        }
    }
}

/// Настройки вида: общие для всех вкладок и сохраняются в настройках программы.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ViewSettings {
    pub rulers: bool,
    pub guides: bool,
    pub lock_guides: bool,
    pub snap: bool,
}

impl Default for ViewSettings {
    fn default() -> Self {
        Self { rulers: true, guides: true, lock_guides: false, snap: true }
    }
}

/// Цели привязки в координатах документа: направляющие, края и центр холста, 0.
#[derive(Clone, Debug, Default)]
pub struct SnapTargets {
    xs: Vec<f64>,
    ys: Vec<f64>,
    /// Допуск в единицах документа.
    tol: f64,
}

impl SnapTargets {
    #[must_use]
    pub fn new(guides: &Guides, canvas: &Canvas, zoom: f64, with_guides: bool) -> Self {
        let (w, h) = (f64::from(canvas.width), f64::from(canvas.height));
        let mut xs = vec![0.0, w, w / 2.0];
        let mut ys = vec![0.0, h, h / 2.0];
        if with_guides {
            xs.extend(&guides.vertical);
            ys.extend(&guides.horizontal);
        }
        Self { xs, ys, tol: SNAP_PX / zoom.max(1e-6) }
    }

    fn nearest(targets: &[f64], v: f64, tol: f64) -> f64 {
        targets
            .iter()
            .copied()
            .filter(|t| (t - v).abs() <= tol)
            .min_by(|a, b| (a - v).abs().total_cmp(&(b - v).abs()))
            .unwrap_or(v)
    }

    /// Точка, притянутая к ближайшим целям по каждой оси отдельно.
    #[must_use]
    pub fn snap(&self, p: Point) -> Point {
        Point::new(Self::nearest(&self.xs, p.x, self.tol), Self::nearest(&self.ys, p.y, self.tol))
    }
}

/// Перетаскиваемая направляющая: ось и индекс в списке.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GuideDrag {
    pub axis: Axis,
    pub index: usize,
}

fn list(guides: &mut Guides, axis: Axis) -> &mut Vec<f64> {
    match axis {
        Axis::Vertical => &mut guides.vertical,
        Axis::Horizontal => &mut guides.horizontal,
    }
}

#[must_use]
pub fn top_ruler(rect: Rect) -> Rect {
    Rect::from_min_max(rect.min + Vec2::new(RULER, 0.0), Pos2::new(rect.right(), rect.top() + RULER))
}

#[must_use]
pub fn left_ruler(rect: Rect) -> Rect {
    Rect::from_min_max(rect.min + Vec2::new(0.0, RULER), Pos2::new(rect.left() + RULER, rect.bottom()))
}

/// Что под курсором: линейка (`None` — новая направляющая) или существующая направляющая.
#[must_use]
pub fn hit(rect: Rect, p: Pos2, guides: &Guides, view: &View, settings: ViewSettings) -> Option<(Axis, Option<usize>)> {
    if settings.rulers && top_ruler(rect).contains(p) {
        return Some((Axis::Horizontal, None));
    }
    if settings.rulers && left_ruler(rect).contains(p) {
        return Some((Axis::Vertical, None));
    }
    if !settings.guides || settings.lock_guides {
        return None;
    }
    let near = |a: f32, b: f32| (a - b).abs() <= GRAB;
    let at = |x: f64, y: f64| view.doc_to_screen(rect.min, Point::new(x, y));
    if let Some(i) = guides.vertical.iter().rposition(|&x| near(at(x, 0.0).x, p.x)) {
        return Some((Axis::Vertical, Some(i)));
    }
    guides.horizontal.iter().rposition(|&y| near(at(0.0, y).y, p.y)).map(|i| (Axis::Horizontal, Some(i)))
}

/// Начать перетаскивание: из линейки создаётся новая направляющая.
pub fn begin(guides: &mut Guides, axis: Axis, index: Option<usize>, pos: Point) -> GuideDrag {
    let index = index.unwrap_or_else(|| {
        let l = list(guides, axis);
        l.push(axis.coord(pos));
        l.len() - 1
    });
    GuideDrag { axis, index }
}

/// Направляющая встаёт на целый пиксель; с Ctrl — точно под курсор.
pub fn update(guides: &mut Guides, d: GuideDrag, pos: Point, ctrl: bool) {
    if let Some(v) = list(guides, d.axis).get_mut(d.index) {
        let raw = d.axis.coord(pos);
        *v = if ctrl { raw } else { raw.round() };
    }
}

/// Отпускание над линейкой (если она видна) или за пределами холста удаляет направляющую.
pub fn finish(guides: &mut Guides, d: GuideDrag, rect: Rect, rulers: bool, p: Option<Pos2>) {
    let inset = if rulers { RULER } else { 0.0 };
    let inner = Rect::from_min_max(rect.min + Vec2::splat(inset), rect.max);
    if p.is_none_or(|p| !inner.contains(p)) {
        let l = list(guides, d.axis);
        if d.index < l.len() {
            l.remove(d.index);
        }
    }
}

pub fn draw_guides(painter: &egui::Painter, rect: Rect, guides: &Guides, view: &View, active: Option<GuideDrag>) {
    let font = egui::FontId::monospace(theme::TEXT_SIZE);
    for (axis, values) in [(Axis::Vertical, &guides.vertical), (Axis::Horizontal, &guides.horizontal)] {
        for (i, &v) in values.iter().enumerate() {
            let hot = active == Some(GuideDrag { axis, index: i });
            let stroke = Stroke::new(if hot { 1.5 } else { 1.0 }, theme::GUIDE);
            let at = view.doc_to_screen(rect.min, Point::new(v, v));
            match axis {
                Axis::Vertical => {
                    painter.line_segment([Pos2::new(at.x, rect.top()), Pos2::new(at.x, rect.bottom())], stroke);
                    if hot {
                        let pos = Pos2::new(at.x + 4.0, rect.top() + RULER + 4.0);
                        painter.text(pos, egui::Align2::LEFT_TOP, format!("x {v:.0}"), font.clone(), theme::GUIDE);
                    }
                }
                Axis::Horizontal => {
                    painter.line_segment([Pos2::new(rect.left(), at.y), Pos2::new(rect.right(), at.y)], stroke);
                    if hot {
                        let pos = Pos2::new(rect.left() + RULER + 4.0, at.y + 4.0);
                        painter.text(pos, egui::Align2::LEFT_TOP, format!("y {v:.0}"), font.clone(), theme::GUIDE);
                    }
                }
            }
        }
    }
}

/// Шаг делений: 1/2/5·10ⁿ единиц документа, не чаще ~60 экранных точек между подписями.
fn tick_step(zoom: f64) -> f64 {
    let target = 60.0 / zoom;
    let mag = 10f64.powf(target.log10().floor());
    [1.0, 2.0, 5.0, 10.0].into_iter().map(|m| m * mag).find(|s| *s >= target).unwrap_or(10.0 * mag)
}

#[allow(clippy::cast_possible_truncation, clippy::cast_precision_loss)]
pub fn draw_rulers(painter: &egui::Painter, rect: Rect, view: &View, pointer: Option<Pos2>) {
    let palette = theme::palette(painter.ctx());
    let (bg, fg) = (palette.ruler_bg, palette.ruler_fg);
    let (top, left) = (top_ruler(rect), left_ruler(rect));
    painter.rect_filled(top, 0.0, bg);
    painter.rect_filled(left, 0.0, bg);
    painter.rect_filled(Rect::from_min_size(rect.min, Vec2::splat(RULER)), 0.0, bg);

    let step = tick_step(view.zoom);
    let minor = step / 5.0;
    let font = egui::FontId::monospace(theme::TEXT_SIZE * 0.8);
    let doc = |p: Pos2| view.screen_to_doc(rect.min, p);
    let screen = |x: f64, y: f64| view.doc_to_screen(rect.min, Point::new(x, y));

    // Горизонтальная линейка (координата X); целый индекс — без накопления ошибки.
    let (x0, x1) = (doc(top.left_top()).x, doc(top.right_top()).x);
    for i in (x0 / minor).floor() as i64..=(x1 / minor).ceil() as i64 {
        let v = i as f64 * minor;
        let x = screen(v, 0.0).x;
        let major = i.rem_euclid(5) == 0;
        let h = if major { RULER * 0.6 } else { RULER * 0.25 };
        painter.line_segment([Pos2::new(x, top.bottom() - h), Pos2::new(x, top.bottom())], Stroke::new(1.0, fg));
        if major {
            painter.text(
                Pos2::new(x + 2.0, top.top() + 1.0),
                egui::Align2::LEFT_TOP,
                format!("{v:.0}"),
                font.clone(),
                fg,
            );
        }
    }
    // Вертикальная линейка (координата Y): подписи повёрнуты вдоль неё.
    let (y0, y1) = (doc(left.left_top()).y, doc(left.left_bottom()).y);
    for i in (y0 / minor).floor() as i64..=(y1 / minor).ceil() as i64 {
        let v = i as f64 * minor;
        let y = screen(0.0, v).y;
        let major = i.rem_euclid(5) == 0;
        let w = if major { RULER * 0.6 } else { RULER * 0.25 };
        painter.line_segment([Pos2::new(left.right() - w, y), Pos2::new(left.right(), y)], Stroke::new(1.0, fg));
        if major {
            let galley = painter.layout_no_wrap(format!("{v:.0}"), font.clone(), fg);
            let pos = Pos2::new(left.left() + 2.0, y - 2.0);
            painter.add(egui::epaint::TextShape::new(pos, galley, fg).with_angle(-std::f32::consts::FRAC_PI_2));
        }
    }
    // Положение курсора на линейках.
    if let Some(p) = pointer.filter(|p| rect.contains(*p)) {
        let s = Stroke::new(1.0, theme::GUIDE);
        painter.line_segment([Pos2::new(p.x, top.top()), Pos2::new(p.x, top.bottom())], s);
        painter.line_segment([Pos2::new(left.left(), p.y), Pos2::new(left.right(), p.y)], s);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn snap_pulls_to_guides_and_canvas_center() {
        let guides = Guides { vertical: vec![100.0], horizontal: vec![] };
        let canvas = Canvas { width: 512, height: 512, background: None };
        let targets = SnapTargets::new(&guides, &canvas, 1.0, true);
        assert_eq!(targets.snap(Point::new(104.0, 250.0)), Point::new(100.0, 256.0));
        assert_eq!(targets.snap(Point::new(120.0, 300.0)), Point::new(120.0, 300.0));
    }

    #[test]
    fn ruler_drag_creates_and_release_outside_removes() {
        let mut guides = Guides::default();
        let d = begin(&mut guides, Axis::Horizontal, None, Point::new(3.0, 40.4));
        update(&mut guides, d, Point::new(3.0, 60.6), false);
        assert_eq!(guides.horizontal, vec![61.0]);
        let rect = Rect::from_min_size(Pos2::ZERO, Vec2::splat(400.0));
        finish(&mut guides, d, rect, true, Some(Pos2::new(100.0, 5.0)));
        assert!(guides.is_empty());
    }
}
