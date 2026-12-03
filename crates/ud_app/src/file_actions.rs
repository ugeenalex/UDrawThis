//! Файловые действия: новый, открыть, сохранить, экспорт и подтверждение
//! несохранённых изменений.

use crate::app::UDrawApp;
use crate::doc_state::DocState;
use crate::i18n::{tf, tr};
use eframe::egui;
use std::path::{Path, PathBuf};
use ud_export::{Exporter, PngLayersExporter, UkeyExporter};

/// Действие, которое ждёт решения о несохранённых изменениях активной вкладки.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PendingAction {
    /// Закрыть активную вкладку.
    CloseTab,
    /// Выйти: вкладки с изменениями закрываются по одной с вопросом.
    Quit,
}

fn udt_dialog() -> rfd::FileDialog {
    rfd::FileDialog::new().add_filter(tr("Рисунок UDrawThis"), &[ud_io::EXTENSION])
}

impl UDrawApp {
    /// «Открыть…»: можно выбрать несколько файлов, каждый — в своей вкладке.
    pub(crate) fn open_dialog(&mut self) {
        if let Some(paths) = udt_dialog().pick_files() {
            for path in paths {
                self.open_path(&path);
            }
        }
    }

    /// Открывает файл во вкладке: уже открытый — переключением на его вкладку,
    /// пустая нетронутая вкладка заменяется.
    pub(crate) fn open_path(&mut self, path: &Path) {
        let path = canonical(path).unwrap_or_else(|| path.to_owned());
        if let Some(i) = self.tab_with_path(&path) {
            self.switch_tab(i);
            return;
        }
        match ud_io::load(&path) {
            Ok(doc) => {
                let opened = DocState::opened(doc, path.clone());
                if self.active_is_pristine() {
                    self.replace_active(opened)
                } else {
                    self.open_tab(opened)
                }
                self.remember_recent(&path);
                self.info(format!("Открыт {}", path.display()));
            }
            Err(err) => {
                // Файла больше нет — из «Недавних» он только мешает.
                if !path.exists() && self.recent.remove(&path) {
                    self.save_recent();
                }
                self.error(format!("Не удалось открыть {}: {err}", path.display()));
            }
        }
    }

    pub(crate) fn clear_recent(&mut self) {
        self.recent.clear();
        self.save_recent();
    }

    fn remember_recent(&mut self, path: &Path) {
        if self.recent.push(path) {
            self.save_recent();
        }
    }

    fn save_recent(&mut self) {
        if let Err(err) = self.recent.save() {
            log::warn!("не сохранить список недавних файлов: {err}");
        }
    }

    /// Выход: спрашивает о каждой вкладке с несохранёнными изменениями.
    pub(crate) fn request_quit(&mut self, ctx: &egui::Context) {
        self.finish_tool();
        match self.first_dirty_tab() {
            Some(i) => {
                self.switch_tab(i);
                self.pending = Some(PendingAction::Quit);
            }
            None => {
                self.allow_close = true;
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            }
        }
    }

    /// Сохраняет; возвращает `true`, если документ записан.
    pub(crate) fn save(&mut self) -> bool {
        match self.doc.path.clone() {
            Some(path) => self.save_to(&path),
            None => self.save_as(),
        }
    }

    pub(crate) fn save_as(&mut self) -> bool {
        let name = format!("{}.{}", self.doc.display_name(), ud_io::EXTENSION);
        let Some(path) = udt_dialog().set_file_name(name).save_file() else { return false };
        self.save_to(&with_extension(path, ud_io::EXTENSION))
    }

    fn save_to(&mut self, path: &Path) -> bool {
        self.finish_tool();
        let open_elsewhere =
            canonical(path).and_then(|p| self.tab_with_path(&p)).is_some_and(|i| i != self.tabs.active());
        if open_elsewhere {
            self.error(format!("{} уже открыт в другой вкладке", path.display()));
            return false;
        }
        match ud_io::save(&self.doc.doc, path) {
            Ok(()) => {
                // Путь хранится каноническим: по нему вкладки узнают уже открытый файл.
                let path = canonical(path).unwrap_or_else(|| path.to_owned());
                self.doc.mark_saved(&path);
                self.remember_recent(&path);
                self.info(format!("Сохранено: {}", path.display()));
                true
            }
            Err(err) => {
                self.error(format!("Не удалось сохранить {}: {err}", path.display()));
                false
            }
        }
    }

    /// Экспорт в .ukey с выбором файла.
    pub(crate) fn export_ukey_as(&mut self) {
        let name = format!("{}.ukey", self.doc.display_name());
        let dialog = rfd::FileDialog::new().add_filter(tr("Проект UKeyAnimate"), &["ukey"]).set_file_name(name);
        let dialog = match self.doc.doc.export.ukey.as_deref().and_then(Path::parent) {
            Some(dir) => dialog.set_directory(dir),
            None => dialog,
        };
        if let Some(path) = dialog.save_file() {
            self.export_ukey_to(&with_extension(path, "ukey"));
        }
    }

    /// «Обновить в UKeyAnimate»: повторный экспорт в запомненный файл.
    pub(crate) fn update_ukey_export(&mut self) {
        match self.doc.doc.export.ukey.clone() {
            Some(path) => self.export_ukey_to(&path),
            None => self.export_ukey_as(),
        }
    }

    fn export_ukey_to(&mut self, path: &Path) {
        self.finish_tool();
        match UkeyExporter::default().export(&self.doc.doc, path) {
            Ok(report) => {
                if self.doc.doc.export.ukey.as_deref() != Some(path) {
                    self.doc.doc.export.ukey = Some(path.to_owned());
                    self.doc.mark_meta_dirty();
                }
                self.info(format!("Экспорт в {}: {}", path.display(), report.summary()));
            }
            Err(err) => self.error(format!("Экспорт в .ukey не удался: {err}")),
        }
    }

    pub(crate) fn export_png_layers(&mut self) {
        self.finish_tool();
        let mut dialog = rfd::FileDialog::new();
        if let Some(dir) = &self.doc.doc.export.png_dir {
            dialog = dialog.set_directory(dir);
        }
        let Some(dir) = dialog.pick_folder() else { return };
        match PngLayersExporter.export(&self.doc.doc, &dir) {
            Ok(report) => {
                if self.doc.doc.export.png_dir.as_deref() != Some(dir.as_path()) {
                    self.doc.doc.export.png_dir = Some(dir.clone());
                    self.doc.mark_meta_dirty();
                }
                self.info(format!("PNG по слоям в {}: {}", dir.display(), report.summary()));
            }
            Err(err) => self.error(format!("Экспорт PNG не удался: {err}")),
        }
    }

    /// Диалог «Сохранить изменения?».
    pub(crate) fn show_pending_dialog(&mut self, ctx: &egui::Context) {
        let Some(action) = self.pending else { return };
        let name = self.doc.display_name();
        let mut choice = None;
        egui::Modal::new(egui::Id::unique("unsaved-changes")).show(ctx, |ui| {
            ui.set_max_width(360.0);
            ui.heading(tr("Несохранённые изменения"));
            ui.label(tf("Сохранить изменения в «{}»?", &[&name]));
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                if ui.button(tr("Сохранить")).clicked() {
                    choice = Some(Choice::Save);
                }
                if ui.button(tr("Не сохранять")).clicked() {
                    choice = Some(Choice::Discard);
                }
                if ui.button(tr("Отмена")).clicked() {
                    choice = Some(Choice::Cancel);
                }
            });
        });
        let Some(choice) = choice else { return };
        self.pending = None;
        let proceed = match choice {
            Choice::Save => self.save(),
            Choice::Discard => true,
            Choice::Cancel => false,
        };
        if !proceed {
            return;
        }
        match action {
            PendingAction::CloseTab => self.close_active_tab(),
            PendingAction::Quit => {
                // Решение принято — вкладка больше не мешает выходу, спрашиваем о следующей.
                self.close_active_tab();
                self.request_quit(ctx);
            }
        }
    }
}

#[derive(Clone, Copy)]
enum Choice {
    Save,
    Discard,
    Cancel,
}

/// Канонический путь существующего файла; у ещё не созданного — канонический каталог и имя.
fn canonical(path: &Path) -> Option<PathBuf> {
    std::fs::canonicalize(path)
        .ok()
        .or_else(|| Some(std::fs::canonicalize(path.parent()?).ok()?.join(path.file_name()?)))
}

fn with_extension(path: PathBuf, ext: &str) -> PathBuf {
    if path.extension().is_some_and(|e| e.eq_ignore_ascii_case(ext)) { path } else { path.with_extension(ext) }
}
