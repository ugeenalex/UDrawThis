//! Холст: вид (пан/зум), перевод ввода в события инструментов и отрисовка.
//!
//! Документ рисуется в текстуру размером с область холста (vello на GPU,
//! при сбое — tiny-skia на CPU) и перерисовывается только при смене ревизии
//! документа или вида. Оверлей инструмента рисует egui поверх.

use crate::canvas_render::{BackendKind, CanvasRenderer};
use crate::guides::{self, Axis, GuideDrag, ViewSettings};
use crate::theme;
use eframe::egui::{self, Color32, Pos2, Rect, Sense, Stroke, Vec2};
use eframe::egui_wgpu;
use kurbo::{Affine, BezPath, PathEl, Point};
use ud_model::{Document, Guides, NodeId, Rgba, StrokeAlign};
use ud_tools::gradient::GradientPart;
use ud_tools::{GradientOverlay, InputEvent, Modifiers, Overlay, OverlayHandle, PointerEvent, SnapLine, Snapper};

const MIN_ZOOM: f64 = 0.05;
const MAX_ZOOM: f64 = 64.0;
const MAX_TEXTURE_SIDE: f32 = 8192.0;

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
    focus: Option<NodeId>,
    workspace: Color32,
    view: View,
    size: [usize; 2],
    ppp: f32,
}

/// Как холст обрабатывает ввод в этом кадре: зависит от инструмента и меню «Вид».
#[derive(Clone, Copy, Debug)]
pub struct InputMode<'a> {
    pub view: ViewSettings,
    /// Активна «рука»: левая кнопка двигает вид.
    pub pan_only: bool,
    /// Притягивать указатель инструмента к направляющим, холсту и объектам.
    pub snap: Option<&'a Snapper>,
    /// Можно ли тянуть существующие направляющие (из линейки — всегда).
    pub grab_guides: bool,
}

pub struct CanvasView {
    pub view: View,
    pub fit_requested: bool,
    renderer: CanvasRenderer,
    cache_key: Option<CacheKey>,
    drawing: bool,
    panning: bool,
    /// Курсор сейчас «рука» (пробел, средняя кнопка, инструмент «Рука»).
    pan_cursor: bool,
    last_pointer: Option<Pos2>,
    pub cursor_doc: Option<Point>,
    /// Перетаскиваемая направляющая и ось направляющей/линейки под курсором.
    guide_drag: Option<GuideDrag>,
    guide_hover: Option<Axis>,
    /// Куда привязался указатель в последнем событии: показывается на холсте.
    pointer_snaps: Vec<SnapLine>,
    /// Модификаторы в прошлом кадре: их смена без движения мыши тоже обновляет наведение (Alt).
    last_mods: egui::Modifiers,
    /// Размер области холста в прошлом кадре: центр для Ctrl+/Ctrl−.
    area: Vec2,
    /// Нажим пера планшета; `pressure` — учитывать ли его в новых штрихах.
    pub tablet: uare_ui::tablet::Tablet,
    pub pressure: bool,
    /// Физических пикселей на точку egui в этом кадре: перо отдаёт пиксели окна.
    pixels_per_point: f32,
    /// Часть холста, не закрытая плавающими панелями: в неё вписывается документ.
    pub free: Option<egui::Rect>,
    /// Кнопки поверх холста («?», «Вписать холст») с прошлого кадра: нажатие на них не
    /// уходит инструменту.
    pub buttons: Vec<egui::Rect>,
}

impl Default for CanvasView {
    fn default() -> Self {
        Self {
            view: View::default(),
            fit_requested: true,
            free: None,
            buttons: Vec::new(),
            renderer: CanvasRenderer::default(),
            cache_key: None,
            drawing: false,
            panning: false,
            pan_cursor: false,
            last_pointer: None,
            cursor_doc: None,
            last_mods: egui::Modifiers::NONE,
            guide_drag: None,
            guide_hover: None,
            pointer_snaps: Vec::new(),
            area: Vec2::ZERO,
            tablet: uare_ui::tablet::Tablet::default(),
            pressure: true,
            pixels_per_point: 1.0,
        }
    }
}

impl CanvasView {
    /// Занимает всю доступную область и переводит ввод в события инструмента.
    /// Линейки и направляющие (`guides`) перехватывают нажатия раньше
    /// инструмента; остальное поведение задаёт `mode`.
    /// Ответ области нужен для контекстного меню (правая кнопка).
    pub fn handle_input(
        &mut self,
        ui: &mut egui::Ui,
        doc: &Document,
        guides: &mut Guides,
        mode: InputMode<'_>,
    ) -> (egui::Response, Vec<InputEvent>) {
        let InputMode { view: settings, pan_only, snap, grab_guides } = mode;
        if snap.is_none() {
            self.pointer_snaps.clear();
        }
        // Закреплённые направляющие и не-выбор: из линейки тянуть можно, существующие — нет.
        let hit_settings = ViewSettings { lock_guides: settings.lock_guides || !grab_guides, ..settings };
        let (rect, response) = ui.allocate_exact_size(ui.available_size(), Sense::click_and_drag());
        let origin = rect.min;
        self.area = rect.size();
        self.pixels_per_point = ui.ctx().pixels_per_point();
        if self.fit_requested && rect.width() > 1.0 {
            // вписываем в свободную от панелей часть и сдвигаем к ней
            let free = self.free.map_or(rect, |f| f.intersect(rect));
            self.fit(doc, free.size());
            self.view.offset += free.min - rect.min;
        }

        let typing = ui.ctx().egui_wants_keyboard_input();
        let (events, space_down, time) =
            ui.input(|i| (i.events.clone(), !typing && i.key_down(egui::Key::Space), i.time));
        // Колесо — масштаб вокруг курсора, Shift+колесо — сдвиг (общее с UKeyAnimate, `uare-ui`).
        let (zoom_delta, scroll) = (uare_ui::camera::wheel_zoom(ui.ctx()), uare_ui::camera::wheel_pan(ui.ctx()));
        let pan_mode = pan_only || space_down;
        let over_button = ui.ctx().pointer_hover_pos().is_some_and(|p| self.buttons.iter().any(|b| b.contains(p)));
        let hovered = response.contains_pointer() && !over_button;

        let mut out = Vec::new();
        for event in events {
            match event {
                egui::Event::PointerButton { pos, button, pressed, modifiers } => {
                    let ev = self.pointer_event(origin, pos, time, modifiers, snap);
                    match (button, pressed) {
                        (egui::PointerButton::Middle, true) if hovered => self.panning = true,
                        (egui::PointerButton::Primary, true) if hovered && pan_mode => self.panning = true,
                        (egui::PointerButton::Primary, true)
                            if hovered
                                && let Some((axis, index)) =
                                    guides::hit(rect, pos, guides, &self.view, hit_settings) =>
                        {
                            let at = self.view.screen_to_doc(origin, pos);
                            self.guide_drag = Some(guides::begin(guides, axis, index, at));
                        }
                        (egui::PointerButton::Primary, false) if self.guide_drag.is_some() => {
                            if let Some(d) = self.guide_drag.take() {
                                guides::finish(guides, d, rect, settings.rulers, Some(pos));
                            }
                        }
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
                    if let Some(d) = self.guide_drag {
                        let ctrl = ui.input(|i| i.modifiers.command);
                        guides::update(guides, d, self.view.screen_to_doc(origin, pos), ctrl);
                    } else if self.panning {
                        if let Some(last) = self.last_pointer {
                            self.view.offset += pos - last;
                        }
                    } else if self.drawing || rect.contains(pos) {
                        let mods = ui.input(|i| i.modifiers);
                        out.push(InputEvent::Move {
                            ev: self.pointer_event(origin, pos, time, mods, snap),
                            pressed: self.drawing,
                        });
                    }
                    self.last_pointer = Some(pos);
                    self.cursor_doc = rect.contains(pos).then(|| self.view.screen_to_doc(origin, pos));
                }
                egui::Event::PointerGone => {
                    if let Some(d) = self.guide_drag.take() {
                        guides::finish(guides, d, rect, settings.rulers, None);
                    }
                    if self.drawing
                        && let Some(pos) = self.last_pointer
                    {
                        out.push(InputEvent::Up(self.pointer_event(origin, pos, time, egui::Modifiers::NONE, snap)));
                    }
                    self.drawing = false;
                    self.panning = false;
                    self.cursor_doc = None;
                    self.pointer_snaps.clear();
                }
                _ => {}
            }
        }

        let mods = ui.input(|i| i.modifiers);
        // указатель ушёл на панель — линии привязки под ней лишние
        if !self.drawing && !response.contains_pointer() {
            self.pointer_snaps.clear();
        }
        if mods != self.last_mods {
            self.last_mods = mods;
            let moved = out.iter().any(|e| matches!(e, InputEvent::Move { .. }));
            if let (false, false, Some(pos)) = (moved, self.drawing, response.hover_pos()) {
                out.push(InputEvent::Move { ev: self.pointer_event(origin, pos, time, mods, snap), pressed: false });
            }
        }

        self.guide_hover = self.guide_drag.map(|d| d.axis).or_else(|| {
            let pos = response.hover_pos().filter(|_| !self.drawing && !pan_mode)?;
            guides::hit(rect, pos, guides, &self.view, hit_settings).map(|(axis, _)| axis)
        });

        if hovered {
            if let Some(pointer) = response.hover_pos() {
                if (zoom_delta - 1.0).abs() > f32::EPSILON {
                    self.view.zoom_at(f64::from(zoom_delta), pointer - origin);
                }
                if scroll != Vec2::ZERO {
                    self.view.offset += scroll;
                }
            }
            if self.panning {
                ui.ctx().set_cursor_icon(egui::CursorIcon::Grabbing);
            } else if pan_mode {
                ui.ctx().set_cursor_icon(egui::CursorIcon::Grab);
            }
        }
        self.pan_cursor = hovered && (pan_mode || self.panning);
        (response, out)
    }

    /// Масштаб вокруг центра области холста (Ctrl+/Ctrl−, меню «Вид»).
    pub fn zoom_center(&mut self, factor: f64) {
        self.view.zoom_at(factor, self.area / 2.0);
    }

    /// Курсор инструмента: системный курсор и значок инструмента рядом с ним.
    pub fn paint_tool_cursor(
        &self,
        ui: &egui::Ui,
        rect: Rect,
        cursor: egui::CursorIcon,
        badge: Option<egui::ImageSource<'static>>,
    ) {
        if self.pan_cursor {
            return;
        }
        if let Some(axis) = self.guide_hover {
            ui.ctx().set_cursor_icon(axis.cursor());
            return;
        }
        let Some(pos) = ui.ctx().pointer_hover_pos().filter(|p| rect.contains(*p)) else { return };
        // Над холстом открыто меню или окно — их курсор главнее.
        if ui.ctx().layer_id_at(pos) != Some(ui.layer_id()) {
            return;
        }
        if self.tablet.pen_active() {
            // Курсор пера под XWayland композитор рисует со сдвигом (горячая точка
            // учитывается неверно), и он не совпадает с линией. Под пером системный
            // курсор прячется, а перекрестие рисует сама программа — ровно в точке ввода.
            ui.ctx().set_cursor_icon(egui::CursorIcon::None);
            uare_ui::pen::paint_cursor(&ui.painter_at(rect), pos, cursor == egui::CursorIcon::Crosshair);
        } else {
            ui.ctx().set_cursor_icon(cursor);
        }
        let Some(badge) = badge else { return };
        let p = theme::palette(ui.ctx());
        let at = Rect::from_min_size(pos + Vec2::new(12.0, 12.0), Vec2::splat(20.0));
        let painter = ui.painter_at(rect);
        painter.rect(at, 4.0, p.panel.gamma_multiply(0.9), Stroke::new(1.0, p.separator), egui::StrokeKind::Inside);
        egui::Image::new(badge).tint(p.text).paint_at(ui, at.shrink(2.0));
    }

    fn pointer_event(
        &mut self,
        origin: Pos2,
        screen: Pos2,
        time: f64,
        m: egui::Modifiers,
        snap: Option<&Snapper>,
    ) -> PointerEvent {
        let pos = self.view.screen_to_doc(origin, screen);
        let ppp = self.pixels_per_point;
        let pressure = if self.pressure { self.tablet.pressure_at([screen.x * ppp, screen.y * ppp]) } else { 1.0 };
        // Alt временно отключает привязку, как в UKeyAnimate (и не мешает правке точек с Alt).
        let (pos, lines) = snap.filter(|_| !m.alt).map_or((pos, Vec::new()), |s| s.snap_point(pos));
        self.pointer_snaps = lines;
        PointerEvent { pos, pressure, time, mods: Modifiers { shift: m.shift, alt: m.alt, ctrl: m.command } }
    }

    pub fn fit(&mut self, doc: &Document, area: Vec2) {
        #[allow(clippy::cast_precision_loss)]
        let size = Vec2::new(doc.canvas.width as f32, doc.canvas.height as f32);
        self.view.fit(size, area);
        self.fit_requested = false;
    }

    #[must_use]
    pub const fn backend(&self) -> BackendKind {
        self.renderer.backend()
    }

    /// Рисует документ, рамку холста и оверлей инструмента.
    #[allow(clippy::too_many_arguments)]
    pub fn paint(
        &mut self,
        ui: &egui::Ui,
        rect: Rect,
        doc: &Document,
        focus: Option<NodeId>,
        overlay: &Overlay,
        settings: ViewSettings,
        render_state: Option<&egui_wgpu::RenderState>,
    ) {
        let painter = ui.painter_at(rect);
        self.update_texture(ui.ctx(), render_state, rect, doc, focus);
        if let Some(texture) = self.renderer.texture() {
            let uv = Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0));
            painter.image(texture, rect, uv, Color32::WHITE);
        }
        let canvas_rect = Rect::from_min_max(
            self.view.doc_to_screen(rect.min, Point::ZERO),
            self.view.doc_to_screen(rect.min, Point::new(f64::from(doc.canvas.width), f64::from(doc.canvas.height))),
        );
        painter.rect_stroke(
            canvas_rect,
            0.0,
            Stroke::new(1.0, theme::palette(ui.ctx()).canvas_stroke),
            egui::StrokeKind::Outside,
        );
        self.paint_overlay(&painter, rect.min, overlay);
        if settings.guides {
            guides::draw_guides(&painter, rect, &doc.guides, &self.view, self.guide_drag);
        }
        if settings.rulers {
            guides::draw_rulers(&painter, rect, &self.view, ui.ctx().pointer_hover_pos());
        }
    }

    fn update_texture(
        &mut self,
        ctx: &egui::Context,
        render_state: Option<&egui_wgpu::RenderState>,
        rect: Rect,
        doc: &Document,
        focus: Option<NodeId>,
    ) {
        let ppp = ctx.pixels_per_point();
        let px = (rect.size() * ppp).min(Vec2::splat(MAX_TEXTURE_SIDE));
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let size = [px.x.round().max(1.0) as usize, px.y.round().max(1.0) as usize];
        let workspace = theme::palette(ctx).viewport;
        let key = CacheKey { revision: doc.revision(), focus, workspace, view: self.view, size, ppp };
        if self.cache_key == Some(key) {
            return;
        }
        #[allow(clippy::cast_possible_truncation)]
        let size_px = [size[0] as u32, size[1] as u32];
        self.renderer.render(ctx, render_state, doc, focus, self.view.to_pixels(ppp), size_px, workspace);
        self.cache_key = Some(key);
    }

    fn paint_overlay(&self, painter: &egui::Painter, origin: Pos2, overlay: &Overlay) {
        let to_screen = |p: Point| self.view.doc_to_screen(origin, p);
        let palette = theme::palette(painter.ctx());
        let accent = palette.accent;
        let handle_fill = palette.handle_fill;
        let active = palette.gizmo;
        let tolerance = 0.25 / self.view.zoom;

        if let Some((path, style)) = &overlay.preview {
            let (color, width) = style.stroke.as_ref().map_or((accent, 1.0), |s| {
                let [r, g, b, a] = s.paint.preview_color().unwrap_or(Rgba::BLACK).to_rgba8();
                #[allow(clippy::cast_possible_truncation)]
                let w = (s.width * self.view.zoom).max(1.0) as f32;
                (Color32::from_rgba_unmultiplied(r, g, b, a), w)
            });
            let align = style.stroke.as_ref().map_or(StrokeAlign::Center, |s| s.align_on(path));
            let pressure = ud_brush::PressureProfile::from_samples(&overlay.preview_samples);
            for line in polylines(path, tolerance) {
                let points: Vec<Pos2> = line.into_iter().map(to_screen).collect();
                match &pressure {
                    Some(profile) => paint_pressure_line(painter, &points, width, color, profile),
                    None => {
                        painter.add(preview_line(points, Stroke::new(width, color), align));
                    }
                }
            }
        }
        for outline in &overlay.outlines {
            for line in polylines(outline, tolerance) {
                let points: Vec<Pos2> = line.into_iter().map(to_screen).collect();
                painter.add(egui::Shape::line(points, Stroke::new(1.5, accent)));
            }
        }
        for bounds in &overlay.boxes {
            let points = bounds.iter().map(|&p| to_screen(p)).collect();
            painter.add(egui::Shape::closed_line(points, Stroke::new(1.0, accent.gamma_multiply(0.6))));
        }
        let snaps = overlay.snaps.iter().chain(&self.pointer_snaps);
        paint_snaps(painter, painter.clip_rect(), snaps, to_screen, accent);
        if let Some(m) = overlay.marquee {
            let r = Rect::from_two_pos(to_screen(m.origin()), to_screen(Point::new(m.x1, m.y1)));
            painter.rect(r, 0.0, accent.gamma_multiply(0.12), Stroke::new(1.0, accent), egui::StrokeKind::Middle);
        }
        for guide in &overlay.guides {
            for line in polylines(guide, tolerance) {
                let points: Vec<Pos2> = line.into_iter().map(to_screen).collect();
                painter.add(egui::Shape::dashed_line(&points, Stroke::new(1.0, accent), 6.0, 4.0));
            }
        }
        for handle in &overlay.handles {
            match *handle {
                OverlayHandle::Handle { anchor, pos } => {
                    painter.line_segment([to_screen(anchor), to_screen(pos)], Stroke::new(1.0, accent));
                    painter.circle(to_screen(pos), 3.5, handle_fill, Stroke::new(1.0, accent));
                }
                OverlayHandle::Control { pos, highlighted } => {
                    let fill = if highlighted { active } else { handle_fill };
                    painter.circle(to_screen(pos), if highlighted { 5.5 } else { 4.5 }, fill, Stroke::new(1.0, accent));
                }
                OverlayHandle::Corner { pos, selected } => {
                    let fill = if selected { accent } else { handle_fill };
                    painter.circle(to_screen(pos), 4.0, fill, Stroke::new(1.0, accent));
                    painter.circle_filled(to_screen(pos), 1.5, if selected { handle_fill } else { accent });
                }
                OverlayHandle::Transform { pos, angle } => {
                    #[allow(clippy::cast_possible_truncation)]
                    let turn = egui::emath::Rot2::from_angle(angle.to_radians() as f32);
                    let corners = [(-3.5, -3.5), (3.5, -3.5), (3.5, 3.5), (-3.5, 3.5)];
                    let points = corners.map(|(x, y)| to_screen(pos) + turn * Vec2::new(x, y)).to_vec();
                    painter.add(egui::Shape::convex_polygon(points, handle_fill, Stroke::new(1.0, accent)));
                }
                OverlayHandle::Node { pos, highlighted } => {
                    let fill = if highlighted { active } else { handle_fill };
                    let r = Rect::from_center_size(to_screen(pos), Vec2::splat(if highlighted { 10.0 } else { 7.0 }));
                    painter.rect(r, 0.0, fill, Stroke::new(1.0, accent), egui::StrokeKind::Middle);
                }
            }
        }
        if let Some(gradient) = &overlay.gradient {
            paint_gradient_axis(painter, gradient, to_screen);
        }
    }
}

/// Ось градиента: двухцветная линия, кружок начала, квадрат конца и опорные
/// точки кружками своего цвета под осью (выбранная — с рамкой цвета ручек).
fn paint_gradient_axis(painter: &egui::Painter, g: &GradientOverlay, to_screen: impl Fn(Point) -> Pos2) {
    let palette = theme::palette(painter.ctx());
    let shadow = Stroke::new(3.0, Color32::from_black_alpha(140));
    let guide = Stroke::new(1.5, theme::GUIDE);
    let hovered = |part: GradientPart| g.hover == Some(part);
    let (start, end) = (to_screen(g.start), to_screen(g.end));
    painter.line_segment([start, end], shadow);
    painter.line_segment([start, end], guide);
    for (i, stop) in g.stops.iter().enumerate() {
        let (anchor, marker) = (to_screen(stop.anchor), to_screen(stop.marker));
        painter.line_segment([anchor, marker], Stroke::new(1.0, theme::GUIDE));
        let [r, gr, b, a] = stop.color.to_rgba8();
        let radius = if hovered(GradientPart::Stop(i)) { 8.0 } else { 7.0 };
        // Подложка показывает прозрачность цвета точки.
        painter.circle_filled(marker, radius, Color32::WHITE);
        painter.circle_filled(marker, radius * 0.5, Color32::from_gray(150));
        painter.circle_filled(marker, radius, Color32::from_rgba_unmultiplied(r, gr, b, a));
        let ring = if stop.active { Stroke::new(2.5, palette.gizmo) } else { Stroke::new(1.5, Color32::WHITE) };
        painter.circle_stroke(marker, radius + 1.0, Stroke::new(1.0, Color32::from_black_alpha(160)));
        painter.circle_stroke(marker, radius, ring);
    }
    let grow = |part| if hovered(part) { 1.5 } else { 0.0 };
    painter.circle(start, 5.0 + grow(GradientPart::Start), palette.handle_fill, guide);
    let r = Rect::from_center_size(end, Vec2::splat(9.0 + 2.0 * grow(GradientPart::End)));
    painter.rect(r, 1.0, palette.handle_fill, guide, egui::StrokeKind::Middle);
}

/// Линия предпросмотра; у обводки внутри или снаружи контур `points` замкнут.
fn preview_line(mut points: Vec<Pos2>, stroke: Stroke, align: StrokeAlign) -> egui::Shape {
    let kind = match align {
        StrokeAlign::Center => return egui::Shape::line(points, stroke),
        StrokeAlign::Outside => egui::StrokeKind::Outside,
        StrokeAlign::Inside => egui::StrokeKind::Inside,
    };
    if let [first, .., last] = points[..]
        && first.distance(last) < 0.01
    {
        points.pop();
    }
    // egui считает стороны по обходу по часовой стрелке
    let doubled_area: f32 = points.iter().zip(points.iter().cycle().skip(1)).map(|(a, b)| a.x * b.y - b.x * a.y).sum();
    if doubled_area < 0.0 {
        points.reverse();
    }
    egui::Shape::closed_line(points, egui::epaint::PathStroke::from(stroke).with_kind(kind))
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

/// Линия превью с толщиной по нажиму: отрезки разной ширины и круглые стыки
/// (egui не заливает невыпуклые контуры, а точный контур строит рендер документа).
fn paint_pressure_line(
    painter: &egui::Painter,
    points: &[Pos2],
    width: f32,
    color: Color32,
    profile: &ud_brush::PressureProfile,
) {
    let mut lengths = Vec::with_capacity(points.len());
    let mut total = 0.0_f32;
    for (i, p) in points.iter().enumerate() {
        if i > 0 {
            total += points[i - 1].distance(*p);
        }
        lengths.push(total);
    }
    // Сужение до f32 безопасно: множитель нажима в диапазоне 0..=1.
    #[allow(clippy::cast_possible_truncation)]
    let widths: Vec<f32> = lengths
        .iter()
        .map(|&s| width * profile.factor(if total > 0.0 { f64::from(s / total) } else { 0.0 }) as f32)
        .collect();
    for (w, pair) in widths.windows(2).zip(points.windows(2)) {
        painter.line_segment([pair[0], pair[1]], Stroke::new((w[0] + w[1]) / 2.0, color));
    }
    for (p, w) in points.iter().zip(&widths) {
        painter.circle_filled(*p, w / 2.0, color);
    }
}

/// Линии и точки привязки: тонкие линии через всю область холста, крестик у точки.
fn paint_snaps<'a>(
    painter: &egui::Painter,
    area: Rect,
    snaps: impl Iterator<Item = &'a SnapLine>,
    to_screen: impl Fn(Point) -> Pos2,
    color: Color32,
) {
    let stroke = Stroke::new(1.0, color.gamma_multiply(0.8));
    for snap in snaps {
        match *snap {
            SnapLine::Vertical(x) => {
                let sx = to_screen(Point::new(x, 0.0)).x;
                painter.line_segment([Pos2::new(sx, area.top()), Pos2::new(sx, area.bottom())], stroke);
            }
            SnapLine::Horizontal(y) => {
                let sy = to_screen(Point::new(0.0, y)).y;
                painter.line_segment([Pos2::new(area.left(), sy), Pos2::new(area.right(), sy)], stroke);
            }
            SnapLine::Point(p) => {
                let c = to_screen(p);
                let d = 5.0;
                painter.line_segment([c + Vec2::new(-d, -d), c + Vec2::new(d, d)], Stroke::new(1.5, color));
                painter.line_segment([c + Vec2::new(-d, d), c + Vec2::new(d, -d)], Stroke::new(1.5, color));
            }
        }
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
