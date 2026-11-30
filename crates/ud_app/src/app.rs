use eframe::egui_wgpu;
use egui::{Key, KeyboardShortcut, Modifiers, Ui};
use egui_dock::{DockArea, DockState, NodeIndex, TabViewer};

use crate::{
    canvas::CanvasView,
    editor::{Editor, ToolKind},
    panels,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Tab {
    Canvas,
    Tools,
    Layers,
}

pub struct UDrawApp {
    dock: DockState<Tab>,
    editor: Editor,
    canvas: CanvasView,
}

impl UDrawApp {
    pub fn new(_cc: &eframe::CreationContext<'_>) -> Self {
        let mut dock = DockState::new(vec![Tab::Canvas]);
        let tree = dock.main_surface_mut();
        tree.split_left(NodeIndex::root(), 0.2, vec![Tab::Tools]);
        tree.split_right(NodeIndex::root(), 0.8, vec![Tab::Layers]);
        Self {
            dock,
            editor: Editor::default(),
            canvas: CanvasView::default(),
        }
    }

    fn shortcuts(&mut self, ui: &mut Ui) {
        const UNDO: KeyboardShortcut = KeyboardShortcut::new(Modifiers::COMMAND, Key::Z);
        const REDO: KeyboardShortcut =
            KeyboardShortcut::new(Modifiers::COMMAND.plus(Modifiers::SHIFT), Key::Z);
        const REDO_Y: KeyboardShortcut = KeyboardShortcut::new(Modifiers::COMMAND, Key::Y);
        if ui.ctx().egui_wants_keyboard_input() {
            return;
        }
        let (undo, redo) = ui.input_mut(|i| {
            // Сначала более длинное сочетание, иначе Ctrl+Z съест Ctrl+Shift+Z.
            let redo = i.consume_shortcut(&REDO) || i.consume_shortcut(&REDO_Y);
            (i.consume_shortcut(&UNDO), redo)
        });
        if redo {
            self.editor.redo();
        } else if undo {
            self.editor.undo();
        }
        let tool = ui.input_mut(|i| {
            [
                (Key::B, ToolKind::Pencil),
                (Key::M, ToolKind::Rectangle),
                (Key::L, ToolKind::Ellipse),
                (Key::Y, ToolKind::Triangle),
            ]
            .into_iter()
            .find(|(key, _)| i.consume_key(Modifiers::NONE, *key))
            .map(|(_, kind)| kind)
        });
        if let Some(kind) = tool {
            self.editor.set_tool(kind);
        }
        let (fit, actual) = ui.input_mut(|i| {
            (
                i.consume_key(Modifiers::COMMAND, Key::Num0),
                i.consume_key(Modifiers::COMMAND, Key::Num1),
            )
        });
        if fit {
            self.canvas.request_fit();
        }
        if actual {
            self.canvas.actual_size();
        }
    }

    fn menu(&mut self, ui: &mut Ui) {
        egui::MenuBar::new().ui(ui, |ui| {
            ui.menu_button("Файл", |ui| {
                if ui.button("Новый").clicked() {
                    self.editor.new_document();
                    self.canvas.request_fit();
                }
                ui.separator();
                if ui.button("Выход").clicked() {
                    ui.ctx().send_viewport_cmd(egui::ViewportCommand::Close);
                }
            });
            ui.menu_button("Правка", |ui| {
                let undo = self
                    .editor
                    .history
                    .undo_label()
                    .map_or("Отменить".to_owned(), |l| format!("Отменить: {l}"));
                if ui
                    .add_enabled(
                        self.editor.history.can_undo(),
                        egui::Button::new(undo).shortcut_text("Ctrl+Z"),
                    )
                    .clicked()
                {
                    self.editor.undo();
                }
                if ui
                    .add_enabled(
                        self.editor.history.can_redo(),
                        egui::Button::new("Повторить").shortcut_text("Ctrl+Shift+Z"),
                    )
                    .clicked()
                {
                    self.editor.redo();
                }
            });
            ui.menu_button("Вид", |ui| {
                if ui
                    .add(egui::Button::new("Вписать холст").shortcut_text("Ctrl+0"))
                    .clicked()
                {
                    self.canvas.request_fit();
                }
                if ui
                    .add(egui::Button::new("Масштаб 100 %").shortcut_text("Ctrl+1"))
                    .clicked()
                {
                    self.canvas.actual_size();
                }
                if ui.button("Приблизить").clicked() {
                    self.canvas.zoom_step(1.25);
                }
                if ui.button("Отдалить").clicked() {
                    self.canvas.zoom_step(0.8);
                }
            });
        });
    }

    fn status(&self, ui: &mut Ui) {
        ui.horizontal(|ui| {
            ui.label(format!(
                "Масштаб: {:.0} %",
                self.canvas.viewport.zoom * 100.0
            ));
            if let Some(p) = self.canvas.cursor_doc() {
                ui.separator();
                ui.label(format!("x {:.1}  y {:.1}", p.x, p.y));
            }
            ui.separator();
            let canvas = &self.editor.doc.canvas;
            ui.label(format!("Холст {}×{}", canvas.width, canvas.height));
        });
    }
}

impl eframe::App for UDrawApp {
    fn ui(&mut self, ui: &mut Ui, frame: &mut eframe::Frame) {
        self.shortcuts(ui);
        egui::Panel::top("menu").show(ui, |ui| self.menu(ui));
        egui::Panel::bottom("status").show(ui, |ui| self.status(ui));

        let render_state = frame.wgpu_render_state().cloned();
        let mut viewer = Viewer {
            editor: &mut self.editor,
            canvas: &mut self.canvas,
            render_state: render_state.as_ref(),
        };
        egui::CentralPanel::no_frame().show(ui, |ui| {
            DockArea::new(&mut self.dock)
                .show_close_buttons(false)
                .show_leaf_close_all_buttons(false)
                .show_leaf_collapse_buttons(false)
                .show_inside(ui, &mut viewer);
        });
    }
}

struct Viewer<'a> {
    editor: &'a mut Editor,
    canvas: &'a mut CanvasView,
    render_state: Option<&'a egui_wgpu::RenderState>,
}

impl TabViewer for Viewer<'_> {
    type Tab = Tab;

    fn id(&mut self, tab: &mut Tab) -> egui::Id {
        egui::Id::unique(("udrawthis-tab", *tab as u8))
    }

    fn title(&mut self, tab: &mut Tab) -> egui::WidgetText {
        match tab {
            Tab::Canvas => "Холст",
            Tab::Tools => "Инструменты",
            Tab::Layers => "Слои",
        }
        .into()
    }

    fn ui(&mut self, ui: &mut Ui, tab: &mut Tab) {
        match tab {
            Tab::Canvas => self.canvas.ui(ui, self.editor, self.render_state),
            Tab::Tools => panels::tools_ui(ui, self.editor),
            Tab::Layers => panels::layers_ui(ui, self.editor),
        }
    }

    fn is_closeable(&self, _tab: &Tab) -> bool {
        false
    }

    fn clear_background(&self, tab: &Tab) -> bool {
        *tab != Tab::Canvas
    }

    fn scroll_bars(&self, tab: &Tab) -> [bool; 2] {
        if *tab == Tab::Canvas {
            [false, false]
        } else {
            [false, true]
        }
    }
}
