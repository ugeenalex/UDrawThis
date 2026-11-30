use eframe::egui_wgpu;
use egui::{Color32, PointerButton, Rect, Sense, Ui, pos2};
use peniko::Color;
use ud_render_vello::{Frame, VelloCanvas};
use ud_tools::{Modifiers, PointerEvent, PointerPhase};

use crate::{editor::Editor, viewport::Viewport};

const PASTEBOARD: Color = Color::new([0.18, 0.18, 0.20, 1.0]);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Gesture {
    Idle,
    Drawing,
    Panning,
}

/// Вьюпорт холста: ввод, пан/зум и вывод текстуры vello.
pub struct CanvasView {
    pub viewport: Viewport,
    renderer: Option<VelloCanvas>,
    texture: Option<egui::TextureId>,
    error: Option<String>,
    gesture: Gesture,
    pending_fit: bool,
    last_size: egui::Vec2,
    cursor_doc: Option<kurbo::Point>,
}

impl Default for CanvasView {
    fn default() -> Self {
        Self {
            viewport: Viewport::default(),
            renderer: None,
            texture: None,
            error: None,
            gesture: Gesture::Idle,
            pending_fit: true,
            last_size: egui::Vec2::ZERO,
            cursor_doc: None,
        }
    }
}

impl CanvasView {
    pub fn request_fit(&mut self) {
        self.pending_fit = true;
    }

    pub fn actual_size(&mut self) {
        self.viewport.actual_size(self.last_size);
    }

    pub fn zoom_step(&mut self, factor: f64) {
        self.viewport.zoom_at(self.last_size / 2.0, factor);
    }

    pub fn cursor_doc(&self) -> Option<kurbo::Point> {
        self.cursor_doc
    }

    pub fn ui(
        &mut self,
        ui: &mut Ui,
        editor: &mut Editor,
        render_state: Option<&egui_wgpu::RenderState>,
    ) {
        let (rect, response) = ui.allocate_exact_size(ui.available_size(), Sense::click_and_drag());
        self.last_size = rect.size();
        if self.pending_fit && rect.width() > 1.0 {
            self.viewport.fit(editor.doc.canvas.rect(), rect.size());
            self.pending_fit = false;
        }

        self.handle_input(ui, &response, rect, editor);
        self.paint(ui, rect, editor, render_state);
    }

    fn handle_input(
        &mut self,
        ui: &Ui,
        response: &egui::Response,
        rect: Rect,
        editor: &mut Editor,
    ) {
        let (space, mods, time, scroll, zoom, moves) = ui.input(|i| {
            let moves: Vec<egui::Pos2> = i
                .events
                .iter()
                .filter_map(|e| {
                    if let egui::Event::PointerMoved(p) = e {
                        Some(*p)
                    } else {
                        None
                    }
                })
                .collect();
            (
                i.key_down(egui::Key::Space),
                i.modifiers,
                i.time,
                i.smooth_scroll_delta,
                i.zoom_delta(),
                moves,
            )
        });
        let modifiers = Modifiers {
            shift: mods.shift,
            alt: mods.alt,
        };
        let to_doc =
            |vp: &Viewport, pos: egui::Pos2| vp.screen_to_doc(Viewport::local(rect.min, pos));

        if response.hovered() {
            if let Some(pos) = response.hover_pos() {
                if zoom != 1.0 {
                    self.viewport
                        .zoom_at(Viewport::local(rect.min, pos), f64::from(zoom));
                }
                self.cursor_doc = Some(to_doc(&self.viewport, pos));
            }
            if zoom == 1.0 && scroll != egui::Vec2::ZERO {
                self.viewport.pan += scroll;
            }
        }

        // Пан: средняя кнопка или пробел + левая.
        let pan_drag = response.dragged_by(PointerButton::Middle)
            || (space && response.dragged_by(PointerButton::Primary));
        if pan_drag && self.gesture != Gesture::Drawing {
            self.gesture = Gesture::Panning;
            self.viewport.pan += response.drag_delta();
        }

        let event = |phase, pos| PointerEvent {
            phase,
            pos,
            pressure: 1.0,
            time,
            modifiers,
        };
        if response.drag_started_by(PointerButton::Primary)
            && !space
            && let Some(pos) = response.interact_pointer_pos()
        {
            self.gesture = Gesture::Drawing;
            editor.handle_pointer(
                &event(PointerPhase::Press, to_doc(&self.viewport, pos)),
                self.viewport.zoom,
            );
        }
        if self.gesture == Gesture::Drawing {
            // Все промежуточные события кадра, чтобы быстрый штрих не терял точки.
            for pos in moves {
                editor.handle_pointer(
                    &event(PointerPhase::Move, to_doc(&self.viewport, pos)),
                    self.viewport.zoom,
                );
            }
            if response.drag_stopped() {
                let pos = response.interact_pointer_pos().or(response.hover_pos());
                if let Some(pos) = pos {
                    editor.handle_pointer(
                        &event(PointerPhase::Release, to_doc(&self.viewport, pos)),
                        self.viewport.zoom,
                    );
                } else {
                    editor.cancel_gesture();
                }
                self.gesture = Gesture::Idle;
            }
        } else if self.gesture == Gesture::Panning && !pan_drag {
            self.gesture = Gesture::Idle;
        }
    }

    fn paint(
        &mut self,
        ui: &mut Ui,
        rect: Rect,
        editor: &Editor,
        render_state: Option<&egui_wgpu::RenderState>,
    ) {
        let painter = ui.painter_at(rect);
        let Some(rs) = render_state else {
            painter.text(
                rect.center(),
                egui::Align2::CENTER_CENTER,
                "Нужен рендерер wgpu",
                Default::default(),
                Color32::RED,
            );
            return;
        };
        if self.renderer.is_none() && self.error.is_none() {
            match VelloCanvas::new(&rs.device) {
                Ok(renderer) => self.renderer = Some(renderer),
                Err(err) => self.error = Some(format!("vello не запустился: {err}")),
            }
        }
        if let Some(error) = &self.error {
            painter.text(
                rect.center(),
                egui::Align2::CENTER_CENTER,
                error,
                Default::default(),
                Color32::RED,
            );
            return;
        }
        let Some(renderer) = self.renderer.as_mut() else {
            return;
        };

        let ppp = f64::from(ui.ctx().pixels_per_point());
        let physical = (
            (rect.width() as f64 * ppp).round() as u32,
            (rect.height() as f64 * ppp).round() as u32,
        );
        let content = ud_scene::build(&editor.doc);
        let overlay = editor.overlay(self.viewport.zoom);
        let frame = Frame {
            size: physical,
            view: kurbo::Affine::scale(ppp) * self.viewport.doc_to_screen(),
            canvas: editor.doc.canvas.rect(),
            canvas_fill: editor
                .doc
                .canvas
                .background
                .map(|c| ud_scene::to_color(c, 1.0)),
            pasteboard: PASTEBOARD,
            content: &content,
            overlay: &overlay,
        };

        let rendered = match renderer.render(&rs.device, &rs.queue, &frame) {
            Ok(rendered) => rendered,
            Err(err) => {
                log::error!("ошибка рендера: {err}");
                return;
            }
        };
        let mut egui_renderer = rs.renderer.write();
        let id = match self.texture {
            Some(id) => {
                if rendered.recreated {
                    egui_renderer.update_egui_texture_from_wgpu_texture(
                        &rs.device,
                        rendered.view,
                        wgpu::FilterMode::Nearest,
                        id,
                    );
                }
                id
            }
            None => {
                let id = egui_renderer.register_native_texture(
                    &rs.device,
                    rendered.view,
                    wgpu::FilterMode::Nearest,
                );
                self.texture = Some(id);
                id
            }
        };
        drop(egui_renderer);
        painter.image(
            id,
            rect,
            Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)),
            Color32::WHITE,
        );
    }
}
