//! Автосохранение вкладок и восстановление после сбоя; хранение копий — в `uare_ui::recovery`.

use crate::app::UDrawApp;
use crate::doc_state::DocState;
use crate::i18n::tf;
use eframe::egui;
use uare_ui::recovery::{Answer, DocStatus, Found, Meta};

impl UDrawApp {
    /// Каждый кадр: копии изменившихся вкладок пишутся в фоне, интерфейс не ждёт диска.
    pub(crate) fn autosave(&mut self, ctx: &egui::Context) {
        let docs: Vec<DocStatus> = (0..self.tabs.len())
            .map(|i| self.tab_doc(i))
            .map(|d| DocStatus { id: d.uid(), revision: d.doc.revision(), dirty: d.is_dirty() })
            .collect();
        for id in self.recovery.due(ctx, &docs) {
            let Some(d) = (0..self.tabs.len()).map(|i| self.tab_doc(i)).find(|d| d.uid() == id) else { continue };
            let (doc, meta) = (d.doc.clone(), Meta { name: d.display_name(), path: d.path.clone() });
            let revision = doc.revision();
            self.recovery.store(id, revision, meta, move |file| ud_io::save(&doc, file).map_err(|e| e.to_string()));
        }
    }

    /// Вопрос о копиях, оставшихся после сбоя.
    pub(crate) fn recovery_window(&mut self, ctx: &egui::Context) {
        let Some(answer) = self.recovery.window(ctx) else { return };
        let found = self.recovery.take_found();
        let mut failed = Vec::new();
        if answer == Answer::Restore {
            let mut error = None;
            // свежая копия открывается последней и остаётся перед глазами
            for copy in found.iter().rev() {
                if let Err(err) = self.restore(copy) {
                    error = Some(tf("Не удалось восстановить {}: {}", &[&copy.meta.name, &err]));
                    failed.push(copy.file.clone());
                }
            }
            match error {
                Some(err) => self.error(err),
                None => self.info(tf("Восстановлено документов: {}. Сохраните их", &[&found.len()])),
            }
        }
        self.recovery.clear_found(&failed);
    }

    fn restore(&mut self, copy: &Found) -> Result<(), String> {
        let doc = ud_io::load(&copy.file).map_err(|e| e.to_string())?;
        let path = copy.meta.path.clone();
        let opened = path.as_deref().and_then(|p| self.tab_with_path(p));
        let state = DocState::recovered(doc, path);
        let (id, revision) = (state.uid(), state.doc.revision());
        if let Some(i) = opened {
            // программу запустили этим же файлом: копия новее того, что на диске
            self.switch_tab(i);
            self.replace_active(state);
        } else {
            self.add_doc(state);
        }
        self.recovery.adopt(copy, id, revision);
        Ok(())
    }
}
