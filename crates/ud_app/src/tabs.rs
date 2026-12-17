//! Вкладки документов. Активный документ живёт в полях приложения (`doc`,
//! `selection`, вид холста…), остальные «припаркованы» в [`Tabs`]. Смена
//! вкладки меняет местами живое состояние и припаркованное, поэтому остальной
//! код работает только с активным документом и про вкладки не знает.

use crate::app::UDrawApp;
use crate::canvas::View;
use crate::doc_state::DocState;
use crate::file_actions::PendingAction;
use crate::i18n::tr;
use crate::icons;
use crate::layers_panel::LayersPanel;
use crate::theme;
use crate::widgets;
use eframe::egui::{self, Pos2, Rect, Sense, Stroke, Vec2};
use ud_model::NodeId;

/// Высота полосы вкладок.
const TAB_HEIGHT: f32 = 30.0;
/// Самая широкая вкладка: длинные имена обрезаются.
const TAB_MAX_WIDTH: f32 = 260.0;

/// Состояние документа, которое хранится вместе с ним, пока вкладка неактивна.
#[derive(Default)]
pub struct DocSession {
    pub doc: DocState,
    pub view: View,
    /// Вид ещё не вписан (новая вкладка): вписать при первом показе.
    pub fit: bool,
    pub active_layer: Option<NodeId>,
    pub selection: Vec<NodeId>,
    pub merged_selection: bool,
    pub isolation: Option<NodeId>,
    pub layers_panel: LayersPanel,
}

impl DocSession {
    #[must_use]
    pub fn new(doc: DocState) -> Self {
        Self { doc, fit: true, ..Self::default() }
    }
}

/// Вкладки: слот активной пуст (`None`), его содержимое — в полях приложения.
pub struct Tabs {
    slots: Vec<Option<DocSession>>,
    active: usize,
}

impl Default for Tabs {
    fn default() -> Self {
        Self { slots: vec![None], active: 0 }
    }
}

impl Tabs {
    #[must_use]
    pub const fn active(&self) -> usize {
        self.active
    }

    #[must_use]
    pub const fn len(&self) -> usize {
        self.slots.len()
    }

    /// Припаркованный документ вкладки `i` (`None` у активной).
    #[must_use]
    pub fn parked(&self, i: usize) -> Option<&DocState> {
        self.slots.get(i)?.as_ref().map(|s| &s.doc)
    }
}

impl UDrawApp {
    /// Забирает живое состояние активного документа.
    fn park(&mut self) -> DocSession {
        self.finish_tool();
        if let Some(tool) = self.tools.current() {
            tool.cancel();
        }
        self.seal_ui_group();
        DocSession {
            doc: std::mem::take(&mut self.doc),
            view: self.canvas.view,
            fit: self.canvas.fit_requested,
            active_layer: self.active_layer.take(),
            selection: std::mem::take(&mut self.selection),
            merged_selection: self.merged_selection,
            isolation: self.isolation.take(),
            layers_panel: std::mem::take(&mut self.layers_panel),
        }
    }

    /// Делает документ сессии активным.
    fn unpark(&mut self, session: DocSession) {
        // Выделенное в окне экспорта — из прежнего документа.
        self.export_dialog.close();
        self.doc = session.doc;
        self.canvas.view = session.view;
        self.canvas.fit_requested = session.fit;
        self.active_layer = session.active_layer;
        self.selection = session.selection;
        self.merged_selection = session.merged_selection;
        self.isolation = session.isolation;
        self.layers_panel = session.layers_panel;
        self.rotation_field = None;
        self.tools.gradient_mut().set_active_stop(None);
        // Миниатюры кистей помнят ключи кистей прошлого документа.
        self.brushes_panel = crate::brushes::BrushesPanel::default();
        self.after_change();
    }

    pub(crate) fn switch_tab(&mut self, index: usize) {
        if index == self.tabs.active || index >= self.tabs.slots.len() {
            return;
        }
        let current = self.park();
        self.tabs.slots[self.tabs.active] = Some(current);
        let next = self.tabs.slots[index].take().unwrap_or_default();
        self.tabs.active = index;
        self.unpark(next);
    }

    /// Открывает документ в новой вкладке справа и делает её активной.
    pub(crate) fn open_tab(&mut self, doc: DocState) {
        let current = self.park();
        self.tabs.slots[self.tabs.active] = Some(current);
        self.tabs.slots.push(None);
        self.tabs.active = self.tabs.slots.len() - 1;
        self.unpark(DocSession::new(doc));
    }

    /// Заменяет документ активной вкладки (открытие файла поверх пустой вкладки).
    pub(crate) fn replace_active(&mut self, doc: DocState) {
        let _old = self.park();
        self.unpark(DocSession::new(doc));
    }

    /// Новый документ в новой вкладке.
    pub(crate) fn new_tab(&mut self) {
        self.open_tab(DocState::new_document());
        self.info("Новый документ");
    }

    /// Вкладка, где уже открыт файл `path`.
    pub(crate) fn tab_with_path(&self, path: &std::path::Path) -> Option<usize> {
        (0..self.tabs.len()).find(|&i| self.tab_doc(i).path.as_deref() == Some(path))
    }

    /// Документ вкладки `i`: живой у активной, припаркованный у остальных.
    pub(crate) fn tab_doc(&self, i: usize) -> &DocState {
        if i == self.tabs.active { &self.doc } else { self.tabs.parked(i).unwrap_or(&self.doc) }
    }

    /// Пустая нетронутая вкладка: открытый файл заменит её, а не встанет рядом.
    pub(crate) fn active_is_pristine(&self) -> bool {
        self.doc.path.is_none() && !self.doc.is_dirty() && self.doc.history.undo_label().is_none()
    }

    /// Закрывает вкладку; с несохранёнными изменениями сначала спрашивает.
    pub(crate) fn request_close_tab(&mut self, index: usize) {
        // Чистую фоновую вкладку закрываем, не уходя с текущей.
        if index != self.tabs.active && self.tabs.parked(index).is_some_and(|d| !d.is_dirty()) {
            self.tabs.slots.remove(index);
            if index < self.tabs.active {
                self.tabs.active -= 1;
            }
            return;
        }
        self.switch_tab(index);
        if self.doc.is_dirty() {
            self.pending = Some(PendingAction::CloseTab);
        } else {
            self.close_active_tab();
        }
    }

    /// Закрывает активную вкладку без вопросов. Последняя вкладка заменяется новым документом.
    pub(crate) fn close_active_tab(&mut self) {
        let _closed = self.park();
        if self.tabs.slots.len() == 1 {
            self.unpark(DocSession::new(DocState::new_document()));
            return;
        }
        self.tabs.slots.remove(self.tabs.active);
        self.tabs.active = self.tabs.active.min(self.tabs.slots.len() - 1);
        let next = self.tabs.slots[self.tabs.active].take().unwrap_or_default();
        self.unpark(next);
    }

    /// Первая вкладка с несохранёнными изменениями.
    pub(crate) fn first_dirty_tab(&self) -> Option<usize> {
        (0..self.tabs.len()).find(|&i| self.tab_doc(i).is_dirty())
    }

    /// Ctrl+Tab / Ctrl+Shift+Tab.
    pub(crate) fn cycle_tab(&mut self, forward: bool) {
        let n = self.tabs.len();
        let next = if forward { (self.tabs.active + 1) % n } else { (self.tabs.active + n - 1) % n };
        self.switch_tab(next);
    }
}

/// Что сделали с полосой вкладок за кадр.
enum TabAction {
    Switch(usize),
    Close(usize),
    New,
}

/// Подпись вкладки: имя, есть ли несохранённые изменения, полный путь для подсказки.
struct TabInfo {
    name: String,
    dirty: bool,
    path: Option<String>,
}

impl TabInfo {
    fn of(doc: &DocState) -> Self {
        Self {
            name: doc.display_name(),
            dirty: doc.is_dirty(),
            path: doc.path.as_ref().map(|p| p.display().to_string()),
        }
    }
}

/// Размер крестика на вкладке.
const CLOSE: f32 = 18.0;

/// Полоса вкладок над холстом, как в UKeyAnimate (`tabs.rs`). Средняя кнопка
/// мыши закрывает вкладку, как в браузере.
pub fn tab_bar(app: &mut UDrawApp, ui: &mut egui::Ui) {
    let infos: Vec<TabInfo> = (0..app.tabs.len()).map(|i| TabInfo::of(app.tab_doc(i))).collect();
    let active = app.tabs.active();
    let mut action = None;
    let scroll = egui::ScrollArea::horizontal()
        .id_salt("tabs")
        .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden);
    scroll.show(ui, |ui| {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 1.0;
            for (i, info) in infos.iter().enumerate() {
                if let Some(hit) = tab(ui, info, i == active) {
                    action = Some(match hit {
                        Hit::Select => TabAction::Switch(i),
                        Hit::Close => TabAction::Close(i),
                    });
                }
            }
            ui.add_space(4.0);
            if widgets::icon_button(ui, icons::PLUS, true, tr("Новый документ (Ctrl+N)")).clicked() {
                action = Some(TabAction::New);
            }
        });
    });
    match action {
        Some(TabAction::Switch(i)) => app.switch_tab(i),
        Some(TabAction::Close(i)) => app.request_close_tab(i),
        Some(TabAction::New) => app.new_tab(),
        None => {}
    }
}

enum Hit {
    Select,
    Close,
}

fn tab(ui: &mut egui::Ui, info: &TabInfo, active: bool) -> Option<Hit> {
    let palette = theme::palette(ui.ctx());
    let font = egui::TextStyle::Body.resolve(ui.style());
    let color = if active { palette.text } else { palette.text_weak };
    let galley = ui.painter().layout_no_wrap(info.name.clone(), font, color);
    let width = (galley.size().x + 14.0 + 8.0 + CLOSE + 8.0).clamp(90.0, TAB_MAX_WIDTH);
    let (rect, response) = ui.allocate_exact_size(Vec2::new(width, TAB_HEIGHT), Sense::click());
    let close_rect =
        Rect::from_center_size(Pos2::new(rect.right() - 8.0 - CLOSE * 0.5, rect.center().y), Vec2::splat(CLOSE));
    let close_hot = response.hover_pos().is_some_and(|p| close_rect.contains(p));

    let painter = ui.painter_at(rect);
    let fill = if active {
        palette.panel
    } else if response.hovered() {
        palette.row_hover
    } else {
        palette.header
    };
    painter.rect_filled(rect, egui::CornerRadius { nw: 4, ne: 4, sw: 0, se: 0 }, fill);
    if active {
        painter.rect_filled(Rect::from_min_size(rect.min, Vec2::new(rect.width(), 2.0)), 0.0, palette.accent);
    }
    // Имя обрезается, если не помещается.
    let text_rect = Rect::from_min_max(
        Pos2::new(rect.left() + 14.0, rect.top()),
        Pos2::new(close_rect.left() - 6.0, rect.bottom()),
    );
    ui.painter_at(text_rect).galley(
        Pos2::new(text_rect.left(), rect.center().y - galley.size().y * 0.5),
        galley,
        color,
    );

    // Справа: под курсором — крестик; иначе точка «есть несохранённое», а у активной — крестик.
    if response.hovered() || (active && !info.dirty) {
        if close_hot {
            painter.rect_filled(close_rect, 3.0, palette.button_hover);
        }
        let tint = if close_hot { palette.text } else { palette.text_weak };
        egui::Image::new(icons::CLOSE).tint(tint).paint_at(ui, close_rect.shrink(3.0));
    } else if info.dirty {
        painter.circle_filled(close_rect.center(), 3.5, palette.text_weak);
    }

    let tip = info.path.clone().unwrap_or_else(|| info.name.clone());
    let tip = if close_hot { tr("Закрыть вкладку (Ctrl+W)").to_owned() } else { tip };
    let response = response.on_hover_text(tip);
    if response.middle_clicked() || (response.clicked() && close_hot) {
        Some(Hit::Close)
    } else if response.clicked() {
        Some(Hit::Select)
    } else {
        // Неактивные вкладки отделены снизу тонкой линией.
        if !active {
            painter.line_segment([rect.left_bottom(), rect.right_bottom()], Stroke::new(1.0, palette.separator));
        }
        None
    }
}
