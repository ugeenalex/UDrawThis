//! Вкладки документов. Активный документ живёт в полях приложения (`doc`,
//! `selection`, вид холста…), остальные «припаркованы» в [`Tabs`]. Смена
//! вкладки меняет местами живое состояние и припаркованное, поэтому остальной
//! код работает только с активным документом и про вкладки не знает.

use crate::app::UDrawApp;
use crate::canvas::View;
use crate::doc_state::DocState;
use crate::file_actions::PendingAction;
use crate::layers_panel::LayersPanel;
use eframe::egui;
use ud_model::NodeId;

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

    /// Документ в новой вкладке, а вместо заглушки стартового экрана — на её месте.
    /// Стартовый экран закрывается.
    pub(crate) fn add_doc(&mut self, doc: DocState) {
        if self.blank {
            self.blank = false;
            self.replace_active(doc);
        } else {
            self.open_tab(doc);
        }
        self.start = None;
    }

    /// Ctrl+N, «Файл → Новый…», «+»: стартовый экран с последним созданным размером.
    pub(crate) fn open_start(&mut self) {
        let [w, h] = self.config.new_size;
        self.start = Some(uare_ui::start::StartScreen::new(w, h));
    }

    /// Вкладка, где уже открыт файл `path`.
    pub(crate) fn tab_with_path(&self, path: &std::path::Path) -> Option<usize> {
        (0..self.tabs.len()).find(|&i| self.tab_doc(i).path.as_deref() == Some(path))
    }

    /// Документ вкладки `i`: живой у активной, припаркованный у остальных.
    pub(crate) fn tab_doc(&self, i: usize) -> &DocState {
        if i == self.tabs.active { &self.doc } else { self.tabs.parked(i).unwrap_or(&self.doc) }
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

    /// Закрывает активную вкладку без вопросов. Вместо последней — заглушка и стартовый экран.
    pub(crate) fn close_active_tab(&mut self) {
        let _closed = self.park();
        if self.tabs.slots.len() == 1 {
            self.unpark(DocSession::new(DocState::default()));
            self.blank = true;
            self.open_start();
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

use uare_ui::tabs::{TabAction, TabInfo};

/// Подпись вкладки документа.
fn tab_info(doc: &DocState) -> TabInfo {
    TabInfo {
        name: doc.display_name(),
        dirty: doc.is_dirty(),
        path: doc.path.as_ref().map(|p| p.display().to_string()),
    }
}

/// Полоса вкладок над всей рабочей областью — общая с UKeyAnimate (`uare-ui`).
pub fn tab_bar(app: &mut UDrawApp, ui: &mut egui::Ui) {
    let infos: Vec<TabInfo> = (0..app.tabs.len()).map(|i| tab_info(app.tab_doc(i))).collect();
    // над стартовым экраном ни одна вкладка не активна: щелчок по любой, и по текущей тоже, возвращает к ней
    let active = app.start.is_none().then(|| app.tabs.active());
    match uare_ui::tabs::bar(ui, &infos, active) {
        Some(TabAction::Select(i)) => {
            app.switch_tab(i);
            app.start = None;
        }
        Some(TabAction::Close(i)) => app.request_close_tab(i),
        Some(TabAction::New) => app.open_start(),
        None => {}
    }
}
