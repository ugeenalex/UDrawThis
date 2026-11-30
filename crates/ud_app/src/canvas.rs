//! Холст: вид (пан/зум), перевод ввода в события инструментов и отрисовка.
//!
//! Допущение v0.1: документ рисуется CPU-бэкендом (tiny-skia) в текстуру
//! размером с область холста и перерисовывается только при смене ревизии
//! документа или вида. GPU-бэкенд vello подключится через тот же
//! `RenderBackend`, когда понадобится производительность на тысячах фигур.

use eframe::egui::{self, Color32, Pos2, Rect, Sense, Stroke, TextureHandle, TextureOptions, Vec2};
use kurbo::{Affine, BezPath, PathEl, Point};
use ud_model::{Document, Paint};
use ud_render_cpu::render_to_pixmap;
use ud_scene::{SceneOptions, build_document};
use ud_tools::{InputEvent, Modifiers, Overlay, OverlayHandle, PointerEvent};

const MIN_ZOOM: f64 = 0.05;
const MAX_ZOOM: f64 = 64.0;
const MAX_TEXTURE_SIDE: f32 = 8192.0;
const WORKSPACE: Color32 = Color32::from_gray(58);
const ACCENT: Color32 = Color32::from_rgb(64, 156, 255);

/// Вид: масштаб и положение начала документа относительно левого верхнего угла холста.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct View {
    pub zoom: f64,
    pub offset: Vec2,
}

impl Default for View {
    fn default() -> Self {
        Self { zoom: 1.0, offset: Vec2::splat(40.0) }
    }
}

impl View {
    #[must_use]
    pub fn doc_to_screen(&self, origin: Pos2, p: Point) -> Pos2 {
        #[allow(clippy::cast_possible_truncation)]
        let v = Vec2::new((p.x * self.zoom) as f32, (p.y * self.zoom) as f32);
        origin + self.offset + v
    }

    #[must_use]
    pub fn screen_to_doc(&self, origin: Pos2, pos: Pos2) -> Point {
        let v = pos - origin - self.offset;
        Point::new(f64::from(v.x) / self.zoom, f64::from(v.y) / self.zoom)
    }

    /// Масштабирует вокруг точки экрана `anchor` (относительно холста).
    pub fn zoom_at(&mut self, factor: f64, anchor: Vec2) {
        let new_zoom = (self.zoom * factor).clamp(MIN_ZOOM, MAX_ZOOM);
        #[allow(clippy::cast_possible_truncation)]
        let k = (new_zoom / self.zoom) as f32;
        self.offset = anchor - (anchor - self.offset) * k;
        self.zoom = new_zoom;
    }

    /// Вписать документ в область с отступом.
    pub fn fit(&mut self, doc_size: Vec2, area: Vec2) {
        let margin = 32.0;
        let avail = (area - Vec2::splat(margin * 2.0)).max(Vec2::splat(16.0));
        let zoom = f64::from((avail.x / doc_size.x).min(avail.y / doc_size.y));
        self.zoom = zoom.clamp(MIN_ZOOM, MAX_ZOOM);
        #[allow(clippy::cast_possible_truncation)]
        let scaled = doc_size * self.zoom as f32;
        self.offset = (area - scaled) / 2.0;
    }

    /// Матрица документ → физические пиксели текстуры холста.
    fn to_pixels(self, pixels_per_point: f32) -> Affine {
        Affine::scale(f64::from(pixels_per_point))
            * Affine::translate((f64::from(self.offset.x), f64::from(self.offset.y)))
            * Affine::scale(self.zoom)
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct CacheKey {
    revision: u64,
    view: View,
    size: [usize; 2],
    ppp: f32,
}

pub struct CanvasView {
    pub view: View,
    pub fit_requested: bool,
    texture: Option<TextureHandle>,
    cache_key: Option<CacheKey>,
    drawing: bool,
    panning: bool,
    last_pointer: Option<Pos2>,
    pub cursor_doc: Option<Point>,
}

impl Default for CanvasView {
    fn default() -> Self {
        Self {
            view: View::default(),
            fit_requested: true,
            texture: None,
            cache_key: None,
            drawing: false,
            panning: false,
            last_pointer: None,
            cursor_doc: None,
        }
    }
}

impl CanvasView {
    /// Занимает всю доступную область и переводит ввод в события инструмента.
    /// `pan_only` — активна «рука»: левая кнопка двигает вид.
    pub fn handle_input(&mut self, ui: &mut egui::Ui, doc: &Document, pan_only: bool) -> (Rect, Vec<InputEvent>) {
        let (rect, response) = ui.allocate_exact_size(ui.available_size(), Sense::click_and_drag());
        let origin = rect.min;
        if self.fit_requested && rect.width() > 1.0 {
            self.fit(doc, rect.size());
        }

        let typing = ui.ctx().egui_wants_keyboard_input();
        let (events, space_down, time, zoom_delta, scroll) = ui.input(|i| {
            (i.events.clone(), !typing && i.key_down(egui::Key::Space), i.time, i.zoom_delta(), i.smooth_scroll_delta)
        });
        let pan_mode = pan_only || space_down;
        let hovered = response.contains_pointer();

        let mut out = Vec::new();
        for event in events {
            match event {
                egui::Event::PointerButton { pos, button, pressed, modifiers } => {
                    let ev = self.pointer_event(origin, pos, time, modifiers);
                    match (button, pressed) {
                        (egui::PointerButton::Middle, true) if hovered => self.panning = true,
                        (egui::PointerButton::Primary, true) if hovered && pan_mode => self.panning = true,
                        (egui::PointerButton::Primary, true) if hovered => {
                            self.drawing = true;
                            out.push(InputEvent::Down(ev));
                        }
                        (egui::PointerButton::Primary, false) if self.drawing => {
                            self.drawing = false;
                            out.push(InputEvent::Up(ev));
                        }
                        (egui::PointerButton::Primary | egui::PointerButton::Middle, false) => self.panning = false,
                        _ => {}
                    }
                    self.last_pointer = Some(pos);
                }
                egui::Event::PointerMoved(pos) => {
                    if self.panning {
                        if let Some(last) = self.last_pointer {
                            self.view.offset += pos - last;
                        }
                    } else if self.drawing || rect.contains(pos) {
                        let mods = ui.input(|i| i.modifiers);
                        out.push(InputEvent::Move { ev: self.pointer_event(origin, pos, time, mods), pressed: self.drawing });
                    }
                    self.last_pointer = Some(pos);
                    self.cursor_doc = rect.contains(pos).then(|| self.view.screen_to_doc(origin, pos));
                }
                egui::Event::PointerGone => {
                    if self.drawing
                        && let Some(pos) = self.last_pointer
                    {
                        out.push(InputEvent::Up(self.pointer_event(origin, pos, time, egui::Modifiers::NONE)));
                    }
                    self.drawing = false;
                    self.panning = false;
                    self.cursor_doc = None;
                }
                _ => {}
            }
        }

        if hovered {
            if let Some(pointer) = response.hover_pos() {
                if (zoom_delta - 1.0).abs() > f32::EPSILON {
                    self.view.zoom_at(f64::from(zoom_delta), pointer - origin);
                } else if scroll != Vec2::ZERO {
                    self.view.offset += scroll;
                }
            }
            let icon = if self.panning {
                egui::CursorIcon::Grabbing
            } else if pan_mode {
                egui::CursorIcon::Grab
            } else {
                egui::CursorIcon::Crosshair
            };
            ui.ctx().set_cursor_icon(icon);
        }
        (rect, out)
    }

    fn pointer_event(&self, origin: Pos2, pos: Pos2, time: f64, m: egui::Modifiers) -> PointerEvent {
        PointerEvent {
            pos: self.view.screen_to_doc(origin, pos),
            // Допущение v0.1: давление пера пока не читается (winit не отдаёт его на Linux).
            pressure: 1.0,
            time,
            mods: Modifiers { shift: m.shift, alt: m.alt, ctrl: m.command },
        }
    }

    pub fn fit(&mut self, doc: &Document, area: Vec2) {
        #[allow(clippy::cast_precision_loss)]
        let size = Vec2::new(doc.canvas.width as f32, doc.canvas.height as f32);
        self.view.fit(size, area);
        self.fit_requested = false;
    }

    /// Рисует документ, рамку холста и оверлей инструмента.
    pub fn paint(&mut self, ui: &egui::Ui, rect: Rect, doc: &Document, overlay: &Overlay) {
        let painter = ui.painter_at(rect);
        painter.rect_filled(rect, 0.0, WORKSPACE);

        let canvas_rect = Rect::from_min_max(
            self.view.doc_to_screen(rect.min, Point::ZERO),
            self.view.doc_to_screen(rect.min, Point::new(f64::from(doc.canvas.width), f64::from(doc.canvas.height))),
        );
        painter.rect_filled(canvas_rect.translate(Vec2::new(3.0, 4.0)), 0.0, Color32::from_black_alpha(70));
        if doc.canvas.background.is_none_or(|bg| bg.a < 1.0) {
            paint_checker(&painter, canvas_rect.intersect(rect));
        }

        self.update_texture(ui.ctx(), rect, doc);
        if let Some(texture) = &self.texture {
            let uv = Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0));
            painter.image(texture.id(), rect, uv, Color32::WHITE);
        }
        painter.rect_stroke(canvas_rect, 0.0, Stroke::new(1.0, Color32::from_gray(20)), egui::StrokeKind::Outside);

        self.paint_overlay(&painter, rect.min, overlay);
    }

    fn update_texture(&mut self, ctx: &egui::Context, rect: Rect, doc: &Document) {
        let ppp = ctx.pixels_per_point();
        let px = (rect.size() * ppp).min(Vec2::splat(MAX_TEXTURE_SIDE));
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let size = [px.x.round().max(1.0) as usize, px.y.round().max(1.0) as usize];
        let key = CacheKey { revision: doc.revision(), view: self.view, size, ppp };
        if self.cache_key == Some(key) {
            return;
        }

        let ops = build_document(doc, SceneOptions::default());
        #[allow(clippy::cast_possible_truncation)]
        let Some(pixmap) = render_to_pixmap(&ops, size[0] as u32, size[1] as u32, self.view.to_pixels(ppp)) else {
            return;
        };
        let image = egui::ColorImage::from_rgba_premultiplied(size, pixmap.data());
        match &mut self.texture {
            Some(texture) => texture.set(image, TextureOptions::NEAREST),
            None => self.texture = Some(ctx.load_texture("udrawthis-canvas", image, TextureOptions::NEAREST)),
        }
        self.cache_key = Some(key);
    }

    fn paint_overlay(&self, painter: &egui::Painter, origin: Pos2, overlay: &Overlay) {
        let to_screen = |p: Point| self.view.doc_to_screen(origin, p);
        let tolerance = 0.25 / self.view.zoom;

        if let Some((path, style)) = &overlay.preview {
            let (color, width) = style.stroke.map_or((ACCENT, 1.0), |s| {
                let Paint::Solid(c) = s.paint;
                let [r, g, b, a] = c.to_rgba8();
                #[allow(clippy::cast_possible_truncation)]
                let w = (s.width * self.view.zoom).max(1.0) as f32;
                (Color32::from_rgba_unmultiplied(r, g, b, a), w)
            });
            for line in polylines(path, tolerance) {
                let points: Vec<Pos2> = line.into_iter().map(to_screen).collect();
                painter.add(egui::Shape::line(points, Stroke::new(width, color)));
            }
        }
        for guide in &overlay.guides {
            for line in polylines(guide, tolerance) {
                let points: Vec<Pos2> = line.into_iter().map(to_screen).collect();
                painter.add(egui::Shape::dashed_line(&points, Stroke::new(1.0, ACCENT), 6.0, 4.0));
            }
        }
        for handle in &overlay.handles {
            match *handle {
                OverlayHandle::Handle { anchor, pos } => {
                    painter.line_segment([to_screen(anchor), to_screen(pos)], Stroke::new(1.0, ACCENT));
                    painter.circle(to_screen(pos), 3.5, Color32::WHITE, Stroke::new(1.0, ACCENT));
                }
                OverlayHandle::Node { pos, highlighted } => {
                    let fill = if highlighted { ACCENT } else { Color32::WHITE };
                    let r = Rect::from_center_size(to_screen(pos), Vec2::splat(if highlighted { 10.0 } else { 7.0 }));
                    painter.rect(r, 0.0, fill, Stroke::new(1.0, ACCENT), egui::StrokeKind::Middle);
                }
            }
        }
    }
}

/// Разбивает путь на ломаные по подпутям.
fn polylines(path: &BezPath, tolerance: f64) -> Vec<Vec<Point>> {
    let mut lines: Vec<Vec<Point>> = Vec::new();
    let mut start = None;
    kurbo::flatten(path.iter(), tolerance, |el| match el {
        PathEl::MoveTo(p) => {
            lines.push(vec![p]);
            start = Some(p);
        }
        PathEl::LineTo(p) => {
            if let Some(line) = lines.last_mut() {
                line.push(p);
            }
        }
        PathEl::ClosePath => {
            if let (Some(line), Some(s)) = (lines.last_mut(), start) {
                line.push(s);
            }
        }
        PathEl::QuadTo(..) | PathEl::CurveTo(..) => {}
    });
    lines.retain(|l| l.len() > 1);
    lines
}

/// Шахматка под прозрачным холстом.
fn paint_checker(painter: &egui::Painter, area: Rect) {
    const CELL: f32 = 10.0;
    painter.rect_filled(area, 0.0, Color32::from_gray(235));
    let dark = Color32::from_gray(205);
    let mut y = area.min.y;
    let mut row = 0u32;
    while y < area.max.y {
        let mut x = area.min.x + if row.is_multiple_of(2) { 0.0 } else { CELL };
        while x < area.max.x {
            let cell = Rect::from_min_size(Pos2::new(x, y), Vec2::splat(CELL)).intersect(area);
            painter.rect_filled(cell, 0.0, dark);
            x += CELL * 2.0;
        }
        y += CELL;
        row += 1;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn screen_doc_roundtrip_and_zoom_anchor() {
        let mut view = View { zoom: 2.0, offset: Vec2::new(10.0, 20.0) };
        let origin = Pos2::new(100.0, 50.0);
        let p = Point::new(7.0, 9.0);
        let back = view.screen_to_doc(origin, view.doc_to_screen(origin, p));
        assert!((back - p).hypot() < 1e-4);

        let anchor = Vec2::new(300.0, 200.0);
        let before = view.screen_to_doc(origin, origin + anchor);
        view.zoom_at(1.7, anchor);
        let after = view.screen_to_doc(origin, origin + anchor);
        assert!((before - after).hypot() < 1e-3, "точка под курсором остаётся на месте");
    }
}
