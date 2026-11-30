use crate::brushes::BrushesPanel;
use crate::canvas::CanvasView;
use crate::doc_state::DocState;
use crate::file_actions::PendingAction;
use crate::panels::{self, LayersPanel};
use crate::settings::ToolSettings;
use crate::toolbox::{ToolBox, ToolKind};
use eframe::egui::{self, Key, KeyboardShortcut, Modifiers};
use eframe::egui_wgpu;
use egui_dock::{DockArea, DockState, NodeIndex, TabViewer};
use std::path::PathBuf;
use ud_model::{Command, GroupKey, NodeId, Paint, Rgba};
use ud_tools::{InputEvent, Overlay, ToolCtx, ToolKey, ToolOutput};

/// Сообщение в строке состояния.
#[derive(Debug, Default)]
pub struct Status {
    pub text: String,
    pub is_error: bool,
}

/// Вкладки раскладки egui_dock.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Tab {
    Canvas,
    Tool,
    Layers,
    Brushes,
    Document,
}

pub struct UDrawApp {
    /// `Option`, чтобы на время отрисовки вкладок отдать `&mut self` их содержимому.
    dock: Option<DockState<Tab>>,
    pub(crate) doc: DocState,
    pub(crate) canvas: CanvasView,
    pub(crate) tools: ToolBox,
    pub(crate) settings: ToolSettings,
    pub(crate) active_layer: Option<NodeId>,
    /// Выделенные фигуры; меняются инструментами выбора и узлов.
    pub(crate) selection: Vec<NodeId>,
    pub(crate) layers_panel: LayersPanel,
    pub(crate) brushes_panel: BrushesPanel,
    pub(crate) status: Status,
    pub(crate) pending: Option<PendingAction>,
    pub(crate) allow_close: bool,
    title: String,
}

impl UDrawApp {
    pub fn new(cc: &eframe::CreationContext<'_>, file: Option<PathBuf>) -> Self {
        cc.egui_ctx.set_theme(egui::Theme::Dark);
        egui_extras::install_image_loaders(&cc.egui_ctx);
        let mut app = Self {
            dock: Some(default_dock()),
            doc: DocState::default(),
            canvas: CanvasView::default(),
            tools: ToolBox::default(),
            settings: ToolSettings::default(),
            active_layer: None,
            selection: Vec::new(),
            layers_panel: LayersPanel::default(),
            brushes_panel: BrushesPanel::default(),
            status: Status::default(),
            pending: None,
            allow_close: false,
            title: String::new(),
        };
        if let Some(path) = file {
            app.open_path(&path);
        }
        app.after_change();
        app
    }

    pub(crate) fn info(&mut self, text: impl Into<String>) {
        self.status = Status { text: text.into(), is_error: false };
    }

    pub(crate) fn error(&mut self, text: impl Into<String>) {
        let text = text.into();
        log::error!("{text}");
        self.status = Status { text, is_error: true };
    }

    pub(crate) fn execute(&mut self, cmd: Box<dyn Command>) {
        self.execute_all(vec![cmd], None);
    }

    /// Команды одним шагом истории; одинаковый `group` подряд — один шаг на весь жест.
    pub(crate) fn execute_all(&mut self, commands: Vec<Box<dyn Command>>, group: Option<GroupKey>) {
        if let Err(err) = self.doc.history.execute_all(&mut self.doc.doc, commands, group) {
            self.error(format!("Не удалось выполнить действие: {err}"));
        }
        self.after_change();
    }

    /// Поддерживает ссылки на узлы после любой правки, отмены или смены документа.
    pub(crate) fn after_change(&mut self) {
        let doc = &self.doc.doc;
        let layers = doc.layers();
        if self.active_layer.is_none_or(|id| !layers.contains(&id)) {
            self.active_layer = layers.last().copied();
        }
        self.selection.retain(|&id| doc.shape(id).is_some());
    }

    /// Новый документ: старые ключи узлов в выделении и черновиках инструментов недействительны.
    pub(crate) fn reset_document_refs(&mut self) {
        self.selection.clear();
        if let Some(tool) = self.tools.current() {
            tool.cancel();
        }
        self.after_change();
    }

    fn tool_ctx(&self) -> ToolCtx<'_> {
        tool_ctx(self, self.tools.kind())
    }

    fn apply_tool_output(&mut self, out: ToolOutput) {
        if let Some(status) = out.status {
            self.error(status);
        }
        if let Some(selection) = out.select {
            self.selection = selection;
            if let Some(layer) = self.selection.last().and_then(|&id| self.doc.doc.root_layer_of(id)) {
                self.active_layer = Some(layer);
            }
        }
        self.execute_all(out.commands, out.group);
    }

    fn dispatch_to_tool(&mut self, events: &[InputEvent]) {
        let kind = self.tools.kind();
        for ev in events {
            // Инструмент живёт в `self.tools`, контекст — в остальных полях: временно забираем ящик.
            let mut tools = std::mem::take(&mut self.tools);
            let out = tools.current().map(|tool| tool.on_event(ev, &tool_ctx(self, kind)));
            self.tools = tools;
            let Some(out) = out else { return };
            self.apply_tool_output(out);
            if matches!(ev, InputEvent::Up(_)) {
                self.doc.history.seal();
            }
        }
    }

    /// Завершает незаконченное построение (перед сменой инструмента, сохранением).
    pub(crate) fn finish_tool(&mut self) {
        let kind = self.tools.kind();
        let mut tools = std::mem::take(&mut self.tools);
        let out = tools.current().map(|t| t.finish(&tool_ctx(self, kind))).unwrap_or_default();
        self.tools = tools;
        self.apply_tool_output(out);
        self.doc.history.seal();
    }

    pub(crate) fn set_tool(&mut self, kind: ToolKind) {
        if self.tools.kind() != kind {
            self.finish_tool();
            self.tools.set_kind(kind);
        }
    }

    pub(crate) fn undo(&mut self) {
        if let Some(tool) = self.tools.current()
            && tool.is_active()
        {
            tool.cancel();
            return;
        }
        match self.doc.history.undo(&mut self.doc.doc) {
            Ok(true) => {}
            Ok(false) => self.info("Нечего отменять"),
            Err(err) => self.error(format!("Отмена не удалась: {err}")),
        }
        self.after_change();
    }

    pub(crate) fn redo(&mut self) {
        match self.doc.history.redo(&mut self.doc.doc) {
            Ok(true) => {}
            Ok(false) => self.info("Нечего повторять"),
            Err(err) => self.error(format!("Повтор не удался: {err}")),
        }
        self.after_change();
    }

    fn handle_shortcuts(&mut self, ctx: &egui::Context) {
        let typing = ctx.egui_wants_keyboard_input();
        let cmd = |key| KeyboardShortcut::new(Modifiers::COMMAND, key);
        let cmd_shift = |key| KeyboardShortcut::new(Modifiers::COMMAND | Modifiers::SHIFT, key);
        let pressed = |s: KeyboardShortcut| ctx.input_mut(|i| i.consume_shortcut(&s));

        // Сочетания с Shift проверяются первыми: consume_shortcut игнорирует лишний Shift.
        if pressed(cmd_shift(Key::S)) {
            self.save_as();
        } else if pressed(cmd(Key::S)) {
            self.save();
        }
        if pressed(cmd_shift(Key::Z)) || pressed(cmd(Key::Y)) {
            self.redo();
        } else if pressed(cmd(Key::Z)) {
            self.undo();
        }
        if pressed(cmd(Key::N)) {
            self.request(PendingAction::New);
        }
        if pressed(cmd(Key::O)) {
            self.request(PendingAction::Open);
        }
        if pressed(cmd(Key::E)) {
            self.update_ukey_export();
        }
        if pressed(cmd(Key::Num0)) {
            self.canvas.fit_requested = true;
        }
        if typing {
            return;
        }

        let key = |k| ctx.input_mut(|i| i.consume_key(Modifiers::NONE, k));
        for kind in ToolKind::ALL {
            if key(kind.key()) {
                self.set_tool(kind);
            }
        }
        let wants_keys = self.tools.current_ref().is_some_and(ud_tools::Tool::wants_keys);
        if wants_keys {
            let mut events = Vec::new();
            for (k, tk) in [
                (Key::Enter, ToolKey::Enter),
                (Key::Escape, ToolKey::Escape),
                (Key::Backspace, ToolKey::Backspace),
                (Key::Delete, ToolKey::Delete),
            ] {
                if key(k) {
                    events.push(InputEvent::Key(tk));
                }
            }
            self.dispatch_to_tool(&events);
        }
    }

    fn update_title(&mut self, ctx: &egui::Context) {
        let dirty = if self.doc.is_dirty() { "*" } else { "" };
        let title = format!("{}{dirty} — UDrawThis", self.doc.display_name());
        if title != self.title {
            ctx.send_viewport_cmd(egui::ViewportCommand::Title(title.clone()));
            self.title = title;
        }
    }

    fn handle_close_request(&mut self, ctx: &egui::Context) {
        if ctx.input(|i| i.viewport().close_requested()) && !self.allow_close && self.doc.is_dirty() {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            self.pending = Some(PendingAction::Quit);
        }
    }
}

fn tool_ctx(app: &UDrawApp, kind: ToolKind) -> ToolCtx<'_> {
    let doc = &app.doc.doc;
    let mut style = app.settings.style(doc);
    if kind == ToolKind::Fill {
        // Заливка как инструмент всегда несёт цвет, даже если для новых фигур она выключена.
        let [r, g, b, a] = app.settings.fill_color;
        style.fill = Some(Paint::Solid(Rgba::new(r, g, b, a)));
    }
    ToolCtx {
        doc,
        layer: app.active_layer,
        style,
        zoom: app.canvas.view.zoom,
        smoothing: app.settings.smoothing,
        selection: &app.selection,
    }
}

fn default_dock() -> DockState<Tab> {
    let mut dock = DockState::new(vec![Tab::Canvas]);
    let tree = dock.main_surface_mut();
    let [_, side] = tree.split_right(NodeIndex::root(), 0.78, vec![Tab::Tool, Tab::Brushes, Tab::Document]);
    tree.split_below(side, 0.4, vec![Tab::Layers]);
    dock
}

impl UDrawApp {
    fn canvas_ui(&mut self, ui: &mut egui::Ui, render_state: Option<&egui_wgpu::RenderState>) {
        let pan_only = self.tools.kind() == ToolKind::Pan;
        let (rect, events) = self.canvas.handle_input(ui, &self.doc.doc, pan_only);
        self.dispatch_to_tool(&events);
        let overlay = self.tools.current_ref().map_or_else(Overlay::default, |t| t.overlay(&self.tool_ctx()));
        self.canvas.paint(ui, rect, &self.doc.doc, &overlay, render_state);
    }
}

impl eframe::App for UDrawApp {
    fn ui(&mut self, ui: &mut egui::Ui, frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        self.handle_close_request(&ctx);
        self.handle_shortcuts(&ctx);
        self.update_title(&ctx);

        egui::Panel::top("menu").show(ui, |ui| panels::menu_bar(self, ui));
        egui::Panel::bottom("status").show(ui, |ui| panels::status_bar(self, ui));
        egui::Panel::left("tools").resizable(false).exact_size(44.0).show(ui, |ui| panels::toolbar(self, ui));

        let render_state = frame.wgpu_render_state().cloned();
        let mut dock = self.dock.take().unwrap_or_else(default_dock);
        egui::CentralPanel::no_frame().show(ui, |ui| {
            let mut viewer = Viewer { app: self, render_state: render_state.as_ref() };
            DockArea::new(&mut dock)
                .show_close_buttons(false)
                .show_leaf_close_all_buttons(false)
                .show_leaf_collapse_buttons(false)
                .show_inside(ui, &mut viewer);
        });
        self.dock = Some(dock);

        self.show_pending_dialog(&ctx);
    }
}

struct Viewer<'a> {
    app: &'a mut UDrawApp,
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
            Tab::Tool => "Инструмент",
            Tab::Layers => "Слои",
            Tab::Brushes => "Кисти",
            Tab::Document => "Документ",
        }
        .into()
    }

    fn ui(&mut self, ui: &mut egui::Ui, tab: &mut Tab) {
        match tab {
            Tab::Canvas => self.app.canvas_ui(ui, self.render_state),
            Tab::Tool => panels::tool_settings(self.app, ui),
            Tab::Layers => panels::layers(self.app, ui),
            Tab::Brushes => crate::brushes::panel(self.app, ui),
            Tab::Document => panels::canvas_settings(self.app, ui),
        }
    }

    fn is_closeable(&self, _tab: &Tab) -> bool {
        false
    }

    fn clear_background(&self, tab: &Tab) -> bool {
        *tab != Tab::Canvas
    }

    fn scroll_bars(&self, tab: &Tab) -> [bool; 2] {
        [false, *tab != Tab::Canvas]
    }
}
