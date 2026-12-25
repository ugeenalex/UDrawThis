//! Файловые действия: новый, открыть, сохранить, экспорт и подтверждение
//! несохранённых изменений.

use crate::app::UDrawApp;
use crate::doc_state::DocState;
use crate::i18n::{tf, tr};
use eframe::egui;
use rfd::FileDialog;
use std::path::{Path, PathBuf};
use ud_model::Document;

/// Прочитанный рисунок или текст ошибки.
pub(crate) type Loaded = Result<Document, String>;

fn read_doc(path: &Path) -> Loaded {
    ud_io::load(path).map_err(|e| e.to_string())
}

pub(crate) fn read_docs(paths: Vec<PathBuf>) -> Vec<(PathBuf, Loaded)> {
    paths.into_iter().map(|p| (read_doc(&p), p)).map(|(doc, path)| (path, doc)).collect()
}

/// Действие, которое ждёт решения о несохранённых изменениях активной вкладки.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PendingAction {
    /// Закрыть активную вкладку.
    CloseTab,
    /// Выйти: вкладки с изменениями закрываются по одной с вопросом.
    Quit,
}

fn udt_dialog() -> FileDialog {
    FileDialog::new().add_filter(tr("Рисунок UDrawThis"), &[ud_io::EXTENSION])
}

impl UDrawApp {
    /// «Открыть…»: можно выбрать несколько файлов, каждый — в своей вкладке.
    pub(crate) fn open_dialog(&mut self) {
        self.jobs.ask("Открываю…", udt_dialog(), FileDialog::pick_files, |paths| {
            let files = read_docs(paths);
            Box::new(move |app, _| app.open_read(files))
        });
    }

    /// Открывает файлы, прочитав их в фоне: в большом рисунке картинки распаковываются секунды.
    pub(crate) fn open_files(&mut self, paths: Vec<PathBuf>) {
        if paths.is_empty() {
            return;
        }
        self.jobs.run("Открываю…", move || {
            let files = read_docs(paths);
            Box::new(move |app, _| app.open_read(files))
        });
    }

    pub(crate) fn open_read(&mut self, files: Vec<(PathBuf, Loaded)>) {
        for (path, loaded) in files {
            self.open_loaded(&path, || loaded);
        }
    }

    /// Открывает файл во вкладке: уже открытый — переключением на его вкладку,
    /// заглушка под стартовым экраном заменяется.
    pub(crate) fn open_path(&mut self, path: &Path) {
        self.open_loaded(path, || read_doc(path));
    }

    fn open_loaded(&mut self, path: &Path, load: impl FnOnce() -> Loaded) {
        if uare_ui::import::extension(path).as_deref() == Some("abr") {
            self.import_abr(vec![path.to_owned()]);
            return;
        }
        let path = canonical(path).unwrap_or_else(|| path.to_owned());
        if let Some(i) = self.tab_with_path(&path) {
            self.start = None;
            self.switch_tab(i);
            return;
        }
        match load() {
            Ok(doc) => {
                let opened = DocState::opened(doc, path.clone());
                self.add_doc(opened);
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
    pub(crate) fn request_quit(&mut self) {
        self.finish_tool();
        match self.first_dirty_tab() {
            Some(i) => {
                self.switch_tab(i);
                self.pending = Some(PendingAction::Quit);
            }
            None => {
                self.allow_close = true;
                self.jobs.ctx().send_viewport_cmd(egui::ViewportCommand::Close);
            }
        }
    }

    pub(crate) fn save(&mut self) {
        self.save_then(None);
    }

    pub(crate) fn save_as(&mut self) {
        self.save_as_then(None);
    }

    /// Сохраняет и, если документ записан, продолжает отложенное действие.
    fn save_then(&mut self, next: Option<PendingAction>) {
        match self.doc.path.clone() {
            Some(path) => {
                if self.save_to(&path)
                    && let Some(action) = next
                {
                    self.proceed(action);
                }
            }
            None => self.save_as_then(next),
        }
    }

    fn save_as_then(&mut self, next: Option<PendingAction>) {
        let name = format!("{}.{}", self.doc.display_name(), ud_io::EXTENSION);
        self.jobs.ask("Сохраняю…", udt_dialog().set_file_name(name), FileDialog::save_file, move |path| {
            Box::new(move |app, _| {
                if app.save_to(&with_extension(path, ud_io::EXTENSION))
                    && let Some(action) = next
                {
                    app.proceed(action);
                }
            })
        });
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

    /// Диалог «Сохранить изменения?».
    pub(crate) fn show_pending_dialog(&mut self, ctx: &egui::Context) {
        let Some(action) = self.pending else { return };
        let name = self.doc.display_name();
        let mut choice = None;
        egui::Modal::new(egui::Id::unique("unsaved-changes")).frame(uare_ui::theme::modal_frame(ctx)).show(ctx, |ui| {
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
        match choice {
            Choice::Save => self.save_then(Some(action)),
            Choice::Discard => self.proceed(action),
            Choice::Cancel => {}
        }
    }

    /// Решение о несохранённых изменениях активной вкладки принято.
    fn proceed(&mut self, action: PendingAction) {
        self.close_active_tab();
        if action == PendingAction::Quit {
            // эта вкладка выходу больше не мешает, спрашиваем о следующей
            self.request_quit();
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
