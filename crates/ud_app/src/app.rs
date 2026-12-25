use crate::about::AboutWindow;
use crate::brushes::BrushesPanel;
use crate::canvas::{CanvasView, InputMode};
use crate::color::ColorUi;
use crate::config::{AppConfig, Panels};
use crate::doc_state::DocState;
use crate::edit::Arrange;
use crate::file_actions::PendingAction;
use crate::i18n::{self, tr};
use crate::icons;
use crate::layers_panel::{self, LayersPanel};
use crate::library::BrushLibrary;
use crate::panels;
use crate::settings::ToolSettings;
use crate::tabs::Tabs;
use crate::theme;
use crate::toolbox::{ToolBox, ToolKind};
use eframe::egui::{self, Key, Modifiers};
use eframe::egui_wgpu;
use std::path::PathBuf;
use uare_ui::recovery::Recovery;
use uare_ui::shortcuts as sc;
use uare_ui::status::Status;
use ud_model::command::TranslateNodes;
use ud_model::kurbo::Vec2;
use ud_model::{Command, Geometry, GroupKey, Node, NodeId, Paint, Rgba};
use ud_tools::{InputEvent, Overlay, Snapper, ToolCtx, ToolCursor, ToolKey, ToolOutput};

/// Шаг масштаба холста по Ctrl+/Ctrl−.
const ZOOM_STEP: f64 = 1.25;

/// Область окна, с которой работали последней.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Focus {
    Canvas,
    Layers,
}

/// Ширина всплывающего раздела у полосы слева от «Свойств».
const DOCK_POPOVER_W: f32 = 360.0;
/// Самая узкая панель «Свойств» — как в UKeyAnimate.
const RIGHT_MIN: f32 = 420.0;

pub struct UDrawApp {
    pub(crate) doc: DocState,
    pub(crate) canvas: CanvasView,
    pub(crate) tools: ToolBox,
    pub(crate) settings: ToolSettings,
    pub(crate) config: AppConfig,
    /// Ширина плавающей панели, изменённая перетаскиванием, — в настройки по отпусканию мыши.
    panels_pending: Option<crate::config::Panels>,
    /// Открытый раздел полосы слева от «Свойств».
    dock_open: Option<usize>,
    /// «Файл → Недавние файлы», общий для всех вкладок и запусков.
    pub(crate) recent: crate::recent::RecentFiles,
    pub(crate) active_layer: Option<NodeId>,
    /// Выделенные объекты холста (фигуры и группы); меняются инструментами и панелью «Слои».
    pub(crate) selection: Vec<NodeId>,
    /// Выделение сделано в панели «Слои» (слой, папка): на холсте одна общая рамка.
    pub(crate) merged_selection: bool,
    /// Группа, в которую вошли двойным щелчком: остальное бледнее и недоступно.
    pub(crate) isolation: Option<NodeId>,
    /// Где был последний щелчок: Ctrl+G в панели «Слои» делает папку, на холсте — группу.
    pub(crate) focus: Focus,
    pub(crate) layers_panel: LayersPanel,
    pub(crate) brushes_panel: BrushesPanel,
    /// Кисти, общие для всех документов.
    pub(crate) library: BrushLibrary,
    /// Системные диалоги и работа с файлами в фоне.
    pub(crate) jobs: crate::jobs::Jobs,
    /// Наборы Photoshop, которые читаются в фоне.
    pub(crate) abr_import: Option<crate::import::AbrImport>,
    pub(crate) color: ColorUi,
    pub(crate) about: AboutWindow,
    /// Окно «Экспорт PNG»: рабочая область, слои, выделенное.
    pub(crate) export_dialog: crate::export_dialog::ExportDialog,
    /// Скопированные объекты (Ctrl+C).
    pub(crate) clipboard: Option<crate::transfer::NodeClip>,
    /// Текст для системного буфера после копирования: без него egui не присылает
    /// событие вставки по Ctrl+V, если системный буфер пуст.
    pub(crate) clipboard_note: Option<String>,
    /// Вершина фигуры, выбранная «Редактором точек» для скругления одного угла.
    pub(crate) corner: Option<(NodeId, usize)>,
    pub(crate) status: Status,
    pub(crate) pending: Option<PendingAction>,
    pub(crate) tabs: Tabs,
    /// Скопированное оформление («Скопировать свойства»), общее для всех вкладок.
    pub(crate) style_clipboard: Option<crate::transfer::StyleClip>,
    pub(crate) allow_close: bool,
    /// Копии несохранённых вкладок на случай сбоя.
    pub(crate) recovery: Recovery,
    /// Стартовый экран: размер нового файла и недавние файлы. `None` — работа с вкладками.
    pub(crate) start: Option<uare_ui::start::StartScreen>,
    /// Единственная вкладка — заглушка под стартовым экраном (запуск или закрыта последняя);
    /// её заменит первый созданный или открытый файл.
    pub(crate) blank: bool,
    /// Жест правки из панели (ползунок, цвет, поле): один шаг истории до отпускания.
    ui_group: Option<GroupKey>,
    /// Сдвиг стрелками: пока стрелки зажаты или нажимаются подряд — один шаг истории.
    nudge_group: Option<GroupKey>,
    /// Цели привязки, пересобираются при смене документа, выделения или настроек.
    snap_cache: SnapCache,
    title: String,
}

impl UDrawApp {
    pub fn new(cc: &eframe::CreationContext<'_>, files: Vec<PathBuf>) -> Self {
        egui_extras::install_image_loaders(&cc.egui_ctx);
        // Ctrl+/Ctrl− масштабируют холст; масштаб интерфейса — в меню «Настройки».
        cc.egui_ctx.options_mut(|o| o.zoom_with_keyboard = false);
        let config = AppConfig::load();
        // Язык нужен до создания документа: имена слоя и кистей по умолчанию переводятся.
        i18n::set_language(config.language);
        let mut canvas = CanvasView::default();
        canvas.tablet = uare_ui::tablet::Tablet::start(cc);
        let settings = ToolSettings { smoothing: config.pencil_smoothing.clamp(0.0, 1.0), ..ToolSettings::default() };
        let mut app = Self {
            // заглушка под стартовым экраном; без номера «Без имени N», его получит созданный файл
            doc: DocState::default(),
            canvas,
            tools: ToolBox::default(),
            settings,
            config,
            panels_pending: None,
            dock_open: None,
            recent: crate::recent::RecentFiles::load(),
            active_layer: None,
            selection: Vec::new(),
            merged_selection: false,
            isolation: None,
            focus: Focus::Canvas,
            layers_panel: LayersPanel::default(),
            brushes_panel: BrushesPanel::default(),
            library: BrushLibrary::open(&cc.egui_ctx),
            jobs: crate::jobs::Jobs::new(&cc.egui_ctx),
            abr_import: None,
            color: ColorUi::default(),
            about: AboutWindow::new(&cc.egui_ctx),
            export_dialog: crate::export_dialog::ExportDialog::default(),
            clipboard: None,
            clipboard_note: None,
            corner: None,
            status: Status::default(),
            pending: None,
            tabs: Tabs::default(),
            style_clipboard: None,
            allow_close: false,
            recovery: Recovery::start(crate::config::own_dir().map(|d| d.join("recovery")), ud_io::EXTENSION),
            start: None,
            blank: false,
            ui_group: None,
            nudge_group: None,
            snap_cache: SnapCache::default(),
            title: String::new(),
        };
        app.apply_config(&cc.egui_ctx);
        app.blank = true;
        for path in files {
            app.open_path(&path);
        }
        // без файлов (или ни один не открылся) — стартовый экран
        if app.blank {
            app.open_start();
        }
        app.after_change();
        app
    }

    pub(crate) fn apply_config(&self, ctx: &egui::Context) {
        i18n::set_language(self.config.language);
        theme::apply(ctx, self.config.theme, self.config.ui_scale);
    }

    /// Меняет настройки программы и сохраняет их в свой файл.
    pub(crate) fn update_config(&mut self, ctx: &egui::Context, edit: impl FnOnce(&mut AppConfig)) {
        let before = self.config;
        edit(&mut self.config);
        if self.config == before {
            return;
        }
        self.apply_config(ctx);
        if let Err(err) = self.config.save() {
            self.error(format!("Не удалось сохранить настройки: {err}"));
        }
    }

    pub(crate) fn info(&mut self, text: impl Into<String>) {
        self.status = Status::info(text);
    }

    pub(crate) fn error(&mut self, text: impl Into<String>) {
        let text = text.into();
        log::error!("{text}");
        self.status = Status::error(text);
    }

    pub(crate) fn execute(&mut self, cmd: Box<dyn Command>) {
        self.execute_all(vec![cmd], None);
    }

    /// Команды одним шагом истории; одинаковый `group` подряд — один шаг на весь жест.
    pub(crate) fn execute_all(&mut self, commands: Vec<Box<dyn Command>>, group: Option<GroupKey>) {
        // пустая правка (панели шлют её каждый кадр) очередь отмены не меняет
        if !commands.is_empty() {
            self.library.yield_turn();
        }
        if let Err(err) = self.doc.history.execute_all(&mut self.doc.doc, commands, group) {
            self.error(format!("Не удалось выполнить действие: {err}"));
        }
        self.after_change();
    }

    /// Правка из панели: пока тянут ползунок или открыт выбор цвета — один шаг истории.
    pub(crate) fn execute_ui_edit(&mut self, commands: Vec<Box<dyn Command>>) {
        let group = self.live_group();
        self.execute_all(commands, Some(group));
    }

    /// Группа жеста правки из панели.
    pub(crate) fn live_group(&mut self) -> GroupKey {
        *self.ui_group.get_or_insert_with(ud_tools::next_group)
    }

    /// Закрывает жест правки из панели, когда кнопка отпущена и ничего не в фокусе.
    fn seal_ui_edit(&mut self, ctx: &egui::Context) {
        let editing = ctx.input(|i| i.pointer.any_down()) || ctx.memory(|m| m.focused().is_some());
        if !editing {
            self.seal_ui_group();
        }
    }

    /// Закрывает жест правки из панели немедленно (смена вкладки).
    pub(crate) fn seal_ui_group(&mut self) {
        if self.ui_group.take().is_some() {
            self.doc.history.seal();
            self.library.seal();
        }
    }

    /// Поддерживает ссылки на узлы после любой правки, отмены или смены документа.
    pub(crate) fn after_change(&mut self) {
        let doc = &self.doc.doc;
        if self.active_layer.is_none_or(|id| !doc.node(id).is_some_and(Node::is_layer)) {
            self.active_layer = doc.drawing_layers().last().copied();
        }
        if self.isolation.is_some_and(|id| !doc.node(id).is_some_and(Node::is_group)) {
            self.isolation = None;
        }
        let scope = self.isolation;
        self.selection.retain(|&id| {
            doc.node(id).is_some_and(Node::is_object) && scope.is_none_or(|g| id != g && doc.is_inside(id, g))
        });
        if self.selection.is_empty() {
            self.merged_selection = false;
        }
    }

    /// Фигуры выделения: группы раскрыты в свои фигуры.
    pub(crate) fn selected_shapes(&self) -> Vec<NodeId> {
        self.doc.doc.expand_shapes(&self.selection)
    }

    /// Новое выделение с холста или из меню: рамка у каждого объекта.
    pub(crate) fn select(&mut self, ids: Vec<NodeId>) {
        if ids != self.selection {
            self.merged_selection = false;
        }
        self.selection = ids;
    }

    /// Пересобирает цели привязки, если изменились документ, выделение или настройки вида.
    fn update_snapper(&mut self) {
        let view = self.config.view;
        let key = SnapKey {
            revision: self.doc.doc.revision(),
            selection: self.selection.clone(),
            isolation: self.isolation,
            guides: self.doc.doc.guides.clone(),
            view,
        };
        if self.snap_cache.key.as_ref() != Some(&key) {
            let doc = &self.doc.doc;
            let mut snapper = Snapper::new(self.canvas.view.zoom);
            if view.snap_canvas {
                snapper.add_canvas(&doc.canvas);
            }
            if view.guides && view.snap_guides {
                snapper.add_guides(&doc.guides);
            }
            snapper.set_pixels(view.snap_pixels);
            if view.snap_objects {
                snapper.add_objects(doc, self.isolation, &self.selection);
            }
            self.snap_cache = SnapCache { key: Some(key), snapper };
        }
        self.snap_cache.snapper.set_zoom(self.canvas.view.zoom);
    }

    /// Привязка, если она включена в меню «Вид».
    pub(crate) fn snapper(&self) -> Option<&Snapper> {
        self.config.view.snap.then_some(&self.snap_cache.snapper)
    }

    /// Стрелки сдвигают выделение на 1 px, с Shift — на 10 (выбранные узлы — в «Редакторе точек»).
    fn handle_nudge(&mut self, ctx: &egui::Context) {
        let arrows = [
            (Key::ArrowLeft, Vec2::new(-1.0, 0.0)),
            (Key::ArrowRight, Vec2::new(1.0, 0.0)),
            (Key::ArrowUp, Vec2::new(0.0, -1.0)),
            (Key::ArrowDown, Vec2::new(0.0, 1.0)),
        ];
        let mut delta = Vec2::ZERO;
        for (key, dir) in arrows {
            // Сначала с Shift: consume_key игнорирует лишний Shift.
            let big = ctx.input_mut(|i| i.count_and_consume_key(Modifiers::SHIFT, key));
            let small = ctx.input_mut(|i| i.count_and_consume_key(Modifiers::NONE, key));
            #[allow(clippy::cast_precision_loss)]
            let steps = (big * 10 + small) as f64;
            delta += dir * steps;
        }
        let held = ctx.input(|i| arrows.iter().any(|(k, _)| i.key_down(*k)));
        if delta == Vec2::ZERO {
            if !held && self.nudge_group.take().is_some() {
                self.doc.history.seal();
            }
            return;
        }
        if self.tools.current_ref().is_some_and(ud_tools::Tool::is_active) {
            return;
        }
        let group = *self.nudge_group.get_or_insert_with(ud_tools::next_group);
        let kind = self.tools.kind();
        let mut tools = std::mem::take(&mut self.tools);
        let out = tools.current().and_then(|t| t.nudge(delta, &tool_ctx(self, kind)));
        self.tools = tools;
        if let Some(out) = out {
            self.apply_tool_output(out.grouped(group));
            return;
        }
        let ids: Vec<NodeId> = self.selection.iter().copied().filter(|&id| self.doc.doc.is_editable(id)).collect();
        if !ids.is_empty() {
            self.execute_all(vec![Box::new(TranslateNodes::new(ids, delta))], Some(group));
        }
    }

    fn tool_ctx(&self) -> ToolCtx<'_> {
        tool_ctx(self, self.tools.kind())
    }

    fn apply_tool_output(&mut self, out: ToolOutput) {
        if let Some(status) = out.status {
            self.error(status);
        }
        if let Some(selection) = out.select {
            self.select(selection);
            if let Some(layer) = self.selection.last().and_then(|&id| self.doc.doc.layer_of(id)) {
                self.active_layer = Some(layer);
            }
        }
        if let Some(corner) = out.corner {
            self.corner = corner;
        }
        if let Some(group) = out.duplicate {
            self.duplicate_in_place(group);
        }
        let before = out.select_created.map(|parent| (parent, self.doc.doc.children_of(Some(parent)).to_vec()));
        self.execute_all(out.commands, out.group);
        // Новая фигура сразу выделена: панель «Фигура» правит её при любом инструменте.
        if let Some((parent, before)) = before {
            let created: Vec<NodeId> =
                self.doc.doc.children_of(Some(parent)).iter().copied().filter(|id| !before.contains(id)).collect();
            if !created.is_empty() {
                self.select(created);
            }
        }
    }

    /// Вершина, выбранная «Редактором точек», пока её фигура выделена и угол у неё есть.
    pub(crate) fn active_corner(&self) -> Option<(NodeId, usize)> {
        let (id, i) = self.corner?;
        let selected = self.selected_shapes().contains(&id);
        let exists = matches!(self.doc.doc.shape(id), Some((Geometry::Primitive(p), _)) if i < p.corner_count());
        (selected && exists).then_some((id, i))
    }

    pub(crate) fn dispatch_to_tool(&mut self, events: &[InputEvent]) {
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
        if self.step_library(true) {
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
        if self.step_library(false) {
            return;
        }
        match self.doc.history.redo(&mut self.doc.doc) {
            Ok(true) => {}
            Ok(false) => self.info("Нечего повторять"),
            Err(err) => self.error(format!("Повтор не удался: {err}")),
        }
        self.after_change();
    }

    pub(crate) fn zoom_canvas(&mut self, factor: f64) {
        self.canvas.zoom_center(factor);
    }

    fn handle_shortcuts(&mut self, ctx: &egui::Context) {
        // Пока открыт вопрос о несохранённых изменениях, вкладки и файлы не трогаем:
        // ответ относится к вкладке, о которой спросили. Окну экспорта клавиши тоже не мешают:
        // «V» или Delete под ним сменили бы инструмент или удалили рисунок.
        if self.pending.is_some() || self.export_dialog.open || self.recovery.asking() || self.jobs.busy() {
            return;
        }
        let typing = ctx.egui_wants_keyboard_input();
        // общая таблица сочетаний UDrawThis и UKeyAnimate; модификаторы сравниваются точно
        let on = |s: &uare_ui::shortcuts::Shortcut| s.pressed(ctx);
        if self.start.is_some() {
            // стартовый экран: только файлы и выход, документа под ним нет
            if on(&sc::OPEN) {
                self.open_dialog();
            }
            if on(&sc::QUIT) {
                self.request_quit();
            }
            return;
        }

        if on(&sc::SAVE_AS) {
            self.save_as();
        } else if on(&sc::SAVE) {
            self.save();
        }
        if on(&sc::REDO) || on(&sc::REDO_ALT) {
            self.redo();
        } else if on(&sc::UNDO) {
            self.undo();
        }
        if on(&sc::NEW) {
            self.open_start();
        }
        if on(&sc::OPEN) {
            self.open_dialog();
        }
        if on(&sc::QUIT) {
            self.request_quit();
        }
        if on(&sc::CLOSE_TAB) {
            self.request_close_tab(self.tabs.active());
        }
        if on(&sc::PREV_TAB) {
            self.cycle_tab(false);
        } else if on(&sc::NEXT_TAB) {
            self.cycle_tab(true);
        }
        if on(&sc::EXPORT_AGAIN) {
            self.export_again();
        }
        if on(&sc::EXPORT) {
            self.open_export(None, crate::layers_panel::export_nodes(self));
        }
        if on(&sc::IMPORT) && self.start.is_none() {
            self.pick_import();
        }
        if !typing && on(&sc::JOIN) {
            self.join_paths();
        }
        if !typing {
            self.handle_edit_shortcuts(ctx);
            self.handle_nudge(ctx);
        }
        let toggle: Option<fn(&mut crate::guides::ViewSettings)> = if on(&sc::SNAP) {
            Some(|v| v.snap = !v.snap)
        } else if on(&sc::GUIDES) {
            Some(|v| v.guides = !v.guides)
        } else if on(&sc::RULERS) {
            Some(|v| v.rulers = !v.rulers)
        } else {
            None
        };
        if let Some(toggle) = toggle {
            self.update_config(ctx, |c| toggle(&mut c.view));
        }
        if on(&sc::ZOOM_FIT) {
            self.canvas.fit_requested = true;
        }
        if on(&sc::ZOOM_100) {
            self.zoom_canvas(1.0 / self.canvas.view.zoom);
        }
        // «+» на основной клавиатуре — это «=» без Shift.
        if on(&sc::ZOOM_IN) || on(&sc::ZOOM_IN_ALT) {
            self.zoom_canvas(ZOOM_STEP);
        }
        if on(&sc::ZOOM_OUT) {
            self.zoom_canvas(1.0 / ZOOM_STEP);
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
        // Цвет как в Illustrator: X — переключить заливку/обводку, Shift+X — поменять, D — по умолчанию.
        if ctx.input_mut(|i| i.consume_key(Modifiers::SHIFT, Key::X)) {
            crate::color::swap_colors(self);
        } else if key(Key::X) {
            self.color.target = self.color.target.other();
        }
        if key(Key::D) {
            crate::color::reset_colors(self);
        }
        if key(Key::C) {
            self.split_at_node();
        }
        // Esc сначала прячет окно цвета (пипетку оно гасит само), и только следующий —
        // для холста: иначе окно висит, ни к чему не относясь
        if self.color.picker.as_ref().is_some_and(|p| !p.core.eyedropper) && key(Key::Escape) {
            self.color.picker = None;
        }
        // Esc, если инструмент ничего не строит: выходит из группы, иначе снимает выделение
        // (общее правило с UKeyAnimate; Ctrl+Shift+A больше не используется).
        if !self.tools.current_ref().is_some_and(ud_tools::Tool::is_active) {
            if self.isolation.is_some() {
                if key(Key::Escape) {
                    self.exit_isolation();
                }
            } else if !self.selection.is_empty() && key(Key::Escape) {
                self.selection.clear();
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

    /// Буфер обмена, порядок и выделение; не срабатывают, пока вводится текст.
    fn handle_edit_shortcuts(&mut self, ctx: &egui::Context) {
        let on = |s: &uare_ui::shortcuts::Shortcut| s.pressed(ctx);
        // egui отдаёт Ctrl+C/X/V событиями буфера обмена, а не нажатиями клавиш.
        let (copy, cut, paste, image) = ctx.input_mut(|i| {
            let mut found: (bool, bool, Option<String>, Option<uare_ui::image::RgbaImage>) = (false, false, None, None);
            i.events.retain(|e| match e {
                // картинка из буфера (скриншот, «Копировать изображение») — новым слоем
                egui::Event::PasteImage(img) => {
                    found.3 = Some(uare_ui::import::pasted_image(img));
                    false
                }
                egui::Event::Copy => {
                    found.0 = true;
                    false
                }
                egui::Event::Cut => {
                    found.1 = true;
                    false
                }
                egui::Event::Paste(text) => {
                    found.2 = Some(text.clone());
                    false
                }
                _ => true,
            });
            found
        });
        if let Some(img) = image {
            self.import_pasted(&img);
        }
        if copy {
            self.copy();
        }
        if cut {
            self.cut();
        }
        // Пока открыто окно цвета, цвет из буфера (#hex, rgb()) уходит в него.
        if let Some(text) = paste
            && !crate::picker::paste(self, &text)
        {
            self.paste();
        }
        if on(&sc::DUPLICATE) {
            self.duplicate();
        }
        if on(&sc::SELECT_ALL) {
            self.select_all();
        }
        // Ctrl+G: в панели «Слои» — папка из выбранных слоёв, на холсте — группа объектов.
        if on(&sc::UNGROUP_ALT) || on(&sc::UNGROUP) {
            self.ungroup_selection();
        } else if on(&sc::GROUP) {
            match self.focus {
                Focus::Layers => crate::layers_panel::group_into_folder(self),
                Focus::Canvas => self.group_selection(),
            }
        }
        if on(&sc::BRING_TO_FRONT) {
            self.arrange(Arrange::ToFront);
        } else if on(&sc::BRING_FORWARD) {
            self.arrange(Arrange::Forward);
        }
        if on(&sc::SEND_TO_BACK) {
            self.arrange(Arrange::ToBack);
        } else if on(&sc::SEND_BACKWARD) {
            self.arrange(Arrange::Backward);
        }
    }

    fn update_title(&mut self, ctx: &egui::Context) {
        let dirty = if self.doc.is_dirty() { "*" } else { "" };
        let name = self.doc.display_name();
        let title = format!("{name}{dirty} — UDrawThis");
        if title != self.title {
            ctx.send_viewport_cmd(egui::ViewportCommand::Title(title.clone()));
            self.title = title;
        }
    }

    fn handle_close_request(&mut self, ctx: &egui::Context) {
        if !ctx.input(|i| i.viewport().close_requested()) || self.allow_close {
            return;
        }
        // экспорт не бросаем на полуслове, а «Сохранить как…» ещё не записал рисунок
        if self.jobs.busy() || self.first_dirty_tab().is_some() {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            if self.pending.is_none() && !self.jobs.busy() {
                self.request_quit();
            }
        }
    }

    /// «Вписать холст» и «?» с управлением мышью — в правом верхнем углу свободной части
    /// холста, как в UKeyAnimate.
    fn viewport_buttons(&mut self, ui: &mut egui::Ui, rect: egui::Rect) {
        let free = self.canvas.free.map_or(rect, |f| f.intersect(rect));
        self.canvas.buttons.clear();
        if !uare_ui::float::fits_view_buttons(free) {
            return;
        }
        let ruler = if self.config.view.rulers { crate::guides::RULER } else { 0.0 };
        let top = free.top().max(rect.top() + ruler) + 10.0;
        let btn = egui::Rect::from_min_size(egui::pos2(free.right() - 40.0, top), egui::vec2(30.0, 28.0));
        let fit = ui
            .put(btn, egui::Button::image(uare_ui::icons::image(icons::FIT, ui)))
            .on_hover_text(tr("Вписать холст (Ctrl+0)"));
        if fit.clicked() {
            self.canvas.fit_requested = true;
        }
        let help = egui::Rect::from_min_size(egui::pos2(btn.left() - 36.0, top), egui::vec2(30.0, 28.0));
        self.canvas.buttons = vec![btn, help];
        let mut child = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(help)
                .layout(egui::Layout::centered_and_justified(egui::Direction::LeftToRight)),
        );
        // сначала — что делает выбранный инструмент, потом управление холстом
        let mouse = tr(
            "Колесо — масштаб вокруг курсора, Shift+колесо — сдвиг по горизонтали; средняя кнопка или пробел — рука; из линейки — направляющая; Ctrl при перетаскивании — без привязки",
        );
        let tool = self.tools.current_ref().map(|t| crate::i18n::tr_msg(t.hint()).into_owned());
        let text = tool.map_or_else(|| mouse.to_owned(), |t| format!("{t}\n\n{mouse}"));
        uare_ui::controls::help(&mut child, &text);
    }

    fn canvas_ui(&mut self, ui: &mut egui::Ui, render_state: Option<&egui_wgpu::RenderState>) {
        let kind = self.tools.kind();
        let pan_only = kind == ToolKind::Pan;
        self.update_snapper();
        let tool_snaps = self.tools.current_ref().is_some_and(|t| t.snaps());
        let snap = (self.config.view.snap && tool_snaps).then_some(&self.snap_cache.snapper);
        // Существующие направляющие двигает только выбор, иначе щелчок по направляющей
        // инструментом рисования уводил бы её вместо точки.
        let grab_guides = kind == ToolKind::Select;
        let mut guides = self.doc.doc.guides.clone();
        self.canvas.pressure = self.settings.pressure;
        let (response, events) = self.canvas.handle_input(
            ui,
            &self.doc.doc,
            &mut guides,
            InputMode { view: self.config.view, pan_only, snap, grab_guides },
        );
        if guides != self.doc.doc.guides {
            self.doc.doc.guides = guides;
            self.doc.mark_meta_dirty();
        }
        let rect = response.rect;
        let eyedropper = crate::picker::eyedropper_active(self);
        if eyedropper {
            // Пипетка забирает щелчок у инструмента; точка — без привязки к направляющим.
            let down = events.iter().find_map(|e| match e {
                InputEvent::Down(ev) => Some(ev.pos),
                _ => None,
            });
            if let Some(pos) = down {
                crate::picker::pick_from_canvas(self, self.canvas.cursor_doc.unwrap_or(pos));
            }
        } else {
            self.dispatch_to_tool(&events);
        }
        if response.clicked() || response.drag_started() || response.secondary_clicked() {
            self.focus = Focus::Canvas;
        }
        let tol = 4.0 / self.canvas.view.zoom;
        let object_at = |app: &Self, pos| {
            ud_tools::hit::shape_at(&app.doc.doc, app.isolation, pos, tol)
                .map(|id| app.doc.doc.object_of(id, app.isolation))
        };
        // Двойной клик выбором: по группе — войти в неё, мимо объектов — выйти на уровень выше.
        if response.double_clicked()
            && kind == ToolKind::Select
            && !eyedropper
            && let Some(pos) = self.canvas.cursor_doc
        {
            match object_at(self, pos) {
                Some(id) if self.doc.doc.node(id).is_some_and(Node::is_group) => self.enter_group(id, pos),
                Some(_) => {}
                None => self.exit_isolation(),
            }
        }
        // Правая кнопка по невыделенному объекту сначала выделяет его, как в Illustrator.
        if response.secondary_clicked()
            && let Some(pos) = self.canvas.cursor_doc
        {
            match object_at(self, pos) {
                Some(id) if !self.selection.contains(&id) => {
                    self.select(vec![id]);
                    self.active_layer = self.doc.doc.layer_of(id).or(self.active_layer);
                }
                Some(_) => {}
                None => self.selection.clear(),
            }
        }
        response.context_menu(|ui| crate::edit::context_menu(self, ui));
        let overlay = self.tools.current_ref().map_or_else(Overlay::default, |t| t.overlay(&self.tool_ctx()));
        self.canvas.paint(ui, rect, &self.doc.doc, self.isolation, &overlay, self.config.view, render_state);
        let (cursor, badge) = match self.tools.current_ref().and_then(ud_tools::Tool::cursor) {
            Some(ToolCursor::Move) => (egui::CursorIcon::Move, None),
            Some(ToolCursor::ResizeHorizontal) => (egui::CursorIcon::ResizeHorizontal, None),
            Some(ToolCursor::ResizeVertical) => (egui::CursorIcon::ResizeVertical, None),
            Some(ToolCursor::ResizeNwSe) => (egui::CursorIcon::ResizeNwSe, None),
            Some(ToolCursor::ResizeNeSw) => (egui::CursorIcon::ResizeNeSw, None),
            Some(ToolCursor::Rotate) => (egui::CursorIcon::Default, Some(crate::icons::ROTATE_CW)),
            Some(ToolCursor::Skew) => (egui::CursorIcon::Default, Some(crate::icons::SKEW)),
            Some(ToolCursor::AddNode) => (egui::CursorIcon::Default, Some(crate::icons::PLUS)),
            Some(ToolCursor::RemoveNode) => (egui::CursorIcon::Default, Some(crate::icons::MINUS)),
            Some(ToolCursor::GradientHandle | ToolCursor::CornerHandle) => (egui::CursorIcon::Grab, None),
            None => (kind.cursor(), kind.badge()),
        };
        let (cursor, badge) =
            if eyedropper { (egui::CursorIcon::Crosshair, Some(crate::icons::EYEDROPPER)) } else { (cursor, badge) };
        // кнопки — после холста, иначе он рисуется поверх них
        self.viewport_buttons(ui, rect);
        self.canvas.paint_tool_cursor(ui, rect, cursor, badge);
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
        // В папку фигуры не кладутся: инструмент сообщит, что нужен слой.
        // Внутри группы новые фигуры добавляются в неё.
        layer: app.insert_target(),
        style,
        zoom: app.canvas.view.zoom,
        smoothing: app.settings.smoothing,
        selection: &app.selection,
        isolation: app.isolation,
        merged: app.merged_selection,
        keep_proportions: app.config.size_lock,
        shape: app.settings.shape_params(kind == ToolKind::Rectangle),
        corner: app.active_corner(),
        snap: app.snapper(),
    }
}

/// От чего зависят цели привязки.
#[derive(Clone, Debug, PartialEq)]
struct SnapKey {
    revision: u64,
    selection: Vec<NodeId>,
    isolation: Option<NodeId>,
    guides: ud_model::Guides,
    view: crate::guides::ViewSettings,
}

#[derive(Default)]
struct SnapCache {
    key: Option<SnapKey>,
    snapper: Snapper,
}

impl eframe::App for UDrawApp {
    /// Обычный выход: копии не нужны. Если несохранённое ещё есть, они остаются.
    fn on_exit(&mut self) {
        if self.first_dirty_tab().is_none() {
            self.recovery.finish();
        }
        self.library.finish();
    }

    fn ui(&mut self, ui: &mut egui::Ui, frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        let palette = theme::palette(&ctx);
        self.handle_close_request(&ctx);
        self.tools.gradient_mut().set_target(self.color.target);
        self.handle_shortcuts(&ctx);
        self.handle_drop(&ctx);
        if let Some(note) = self.clipboard_note.take() {
            ctx.copy_text(note);
        }
        self.update_title(&ctx);
        self.recovery_window(&ctx);
        self.autosave(&ctx);
        self.tick_library(&ctx);
        self.tick_abr(&ctx);
        self.tick_jobs(&ctx, frame);

        let bar = |fill| egui::Frame::new().fill(fill).inner_margin(egui::Margin::symmetric(16, 3));
        egui::Panel::top("menu").frame(bar(palette.bg)).show(ui, |ui| panels::menu_bar(self, ui));
        // Вкладки — над всей рабочей областью (слои, холст, свойства), как в UKeyAnimate;
        // над стартовым экраном — только если есть открытые файлы.
        if self.start.is_none() || !self.blank {
            egui::Panel::top("tabs")
                .frame(egui::Frame::new().fill(palette.bg).inner_margin(uare_ui::tabs::MARGIN))
                .resizable(false)
                .show(ui, |ui| crate::tabs::tab_bar(self, ui));
        }
        egui::Panel::bottom("status").frame(bar(palette.bg)).show(ui, |ui| panels::status_bar(self, ui));

        if self.start.is_some() {
            egui::CentralPanel::default().frame(egui::Frame::new()).show(ui, |ui| crate::start::show(self, ui));
            self.about.ui(&ctx, self.canvas.backend().label());
            self.show_pending_dialog(&ctx);
            self.jobs_overlay(&ctx);
            return;
        }

        // холст — во всё окно, панели плавают над ним и сворачиваются в значки
        let area = ui.available_rect_before_wrap();
        let ruler = if self.config.view.rulers { crate::guides::RULER } else { 0.0 };
        let inner = egui::Rect::from_min_max(area.min + egui::vec2(ruler, ruler), area.max);
        let before = self.panels_pending.unwrap_or(self.config.panels);
        let (mut dl, mut dr) = (before.left, before.right);
        // поля «Свойств» по сетке с обозначениями и единицами не помещаются в панель уже RIGHT_MIN
        dr.size = dr.size.max(RIGHT_MIN);
        let place = uare_ui::float::place(inner, dl, dr, None);
        // полоса инструментов — у правого края «Слоёв» (или под значком свёрнутой панели)
        let strip_pos = if dl.open {
            egui::pos2(place.left.right() + uare_ui::float::GAP, place.left.top())
        } else {
            egui::pos2(place.left.left(), place.left.bottom() + uare_ui::float::GAP)
        };
        let strip_w = 48.0;
        let mut free = place.free;
        free.min.x = free.min.x.max(strip_pos.x + strip_w);
        // полоса разделов — слева от «Свойств» (под их значком, если свёрнуты)
        let docks_pos = if dr.open {
            egui::pos2(place.right.left() - uare_ui::float::GAP - uare_ui::float::STRIP_W, place.right.top())
        } else {
            egui::pos2(place.right.left(), place.right.bottom() + uare_ui::float::GAP)
        };
        let popover_w = if self.dock_open.is_some() { DOCK_POPOVER_W + uare_ui::float::GAP } else { 0.0 };
        free.max.x = free.max.x.min(docks_pos.x - popover_w).max(free.min.x);
        self.canvas.free = Some(free);

        let render_state = frame.wgpu_render_state().cloned();
        egui::CentralPanel::no_frame().show(ui, |ui| self.canvas_ui(ui, render_state.as_ref()));

        use uare_ui::float::{self as fl, Edge};
        fl::panel(
            &ctx,
            "udraw-layers",
            place.left,
            Edge::Left,
            &mut dl,
            tr("Слои"),
            true,
            uare_ui::icons::SIDEBAR_LEFT,
            220.0..=480.0,
            |ui, _| {
                layers_panel::layers(self, ui);
            },
        );
        fl::panel(
            &ctx,
            "udraw-props",
            place.right,
            Edge::Right,
            &mut dr,
            tr("Свойства"),
            true,
            uare_ui::icons::SIDEBAR_RIGHT,
            RIGHT_MIN..=600.0,
            |ui, _| {
                panels::properties(self, ui);
            },
        );
        // разделы у полосы слева от «Свойств»: образцы, кисти, выравнивание, привязка, проект
        let items = [
            fl::DockItem { icon: icons::PALETTE, title: tr("Образцы"), enabled: true },
            fl::DockItem { icon: icons::BRUSH, title: tr("Кисти"), enabled: true },
            fl::DockItem {
                icon: uare_ui::icons::ALIGN, title: tr("Выравнивание"), enabled: panels::can_align(self)
            },
            fl::DockItem { icon: uare_ui::icons::MAGNET, title: tr("Привязка"), enabled: true },
            fl::DockItem {
                icon: uare_ui::icons::ADJUSTMENTS, title: tr("Настройки проекта"), enabled: true
            },
        ];
        let docks = fl::strip(&ctx, "udraw-docks", docks_pos, &items, &mut self.dock_open);
        if let Some(i) = self.dock_open {
            fl::popover(&ctx, "udraw-dock-pop", i, docks, DOCK_POPOVER_W, inner.bottom() - fl::GAP, |ui| match i {
                0 => crate::color::swatches_section(self, ui),
                1 => crate::brushes::section(self, ui),
                2 => panels::align_section(self, ui),
                3 => panels::snap_section(self, ui),
                _ => panels::project_section(self, ui),
            });
        }
        fl::card(&ctx, "udraw-toolstrip", strip_pos, 8, |ui| {
            ui.set_width(strip_w - 16.0);
            panels::toolbar(self, ui);
        });

        let now = Panels { left: dl.rounded(), right: dr.rounded() };
        let dragging = ctx.input(|i| i.pointer.any_down());
        if now != self.config.panels {
            let toggled =
                now.left.open != self.config.panels.left.open || now.right.open != self.config.panels.right.open;
            if dragging && !toggled {
                // ширина пишется в настройки по отпусканию мыши
                self.panels_pending = Some(now);
            } else {
                self.panels_pending = None;
                self.update_config(&ctx, |c| c.panels = now);
            }
        } else {
            self.panels_pending = None;
        }

        crate::picker::window(self, &ctx);
        self.about.ui(&ctx, self.canvas.backend().label());
        if let Some(v) = self.about.take_announcement() {
            self.info(crate::i18n::tf("Доступна версия {}", &[&v]));
        }
        crate::export_dialog::window(self, &ctx);
        self.show_pending_dialog(&ctx);
        self.jobs_overlay(&ctx);
        self.seal_ui_edit(&ctx);
    }
}
