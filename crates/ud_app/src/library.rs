//! Библиотека кистей — общий для всех документов список с папками.
//!
//! Это такой же документ `.udt` (`$XDG_CONFIG_HOME/udrawthis/brushes.udt`), только без
//! рисунка: у него свои кисти, картинки, папки и своя история. Рисунок хранит копии кистей,
//! которыми обведены его фигуры, поэтому открывается одинаково на любом компьютере; копию и
//! кисть библиотеки связывает [`BrushDef::uid`].

use crate::app::UDrawApp;
use crate::i18n::{tf, tr};
use eframe::egui;
use std::collections::{BTreeSet, HashMap};
use std::hash::{BuildHasher, RandomState};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, channel};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};
use ud_model::{BrushDef, BrushId, Canvas, Command, Document, GroupKey, History, ImageAsset, ImageId};

const FILE: &str = "brushes.udt";
/// Пауза после последней правки, прежде чем писать файл: ползунок не пишет его каждый кадр.
const SAVE_DELAY: Duration = Duration::from_secs(1);

/// Итог чтения: библиотека и, если файл испорчен, ошибка.
type Loaded = (Document, Option<String>);

pub struct BrushLibrary {
    doc: Document,
    history: History,
    /// Кисть новых обводок ([`BrushDef::uid`]); `None` — простая обводка.
    pub chosen: Option<u64>,
    /// Последним правили список кистей, а не рисунок: Ctrl+Z относится к нему.
    turn: bool,
    path: Option<PathBuf>,
    loading: Option<Receiver<Loaded>>,
    changed: Option<Instant>,
    writing: Option<JoinHandle<Result<(), String>>>,
}

fn empty() -> Document {
    Document::with_defaults(Canvas::default(), "", Vec::new())
}

/// Ключ новой кисти: случайный, чтобы кисти с разных компьютеров не совпали.
fn new_uid() -> u64 {
    std::iter::repeat_with(|| RandomState::new().hash_one(Instant::now())).find(|&id| id != 0).unwrap_or(1)
}

fn defaults() -> Document {
    let mut doc = empty();
    for def in BrushDef::defaults_named(tr("Сужение"), tr("Каллиграфия")) {
        doc.add_brush(BrushDef { uid: new_uid(), ..def });
    }
    doc
}

fn read(path: &Path) -> Loaded {
    if !path.exists() {
        return (defaults(), None);
    }
    match ud_io::load(path) {
        Ok(mut doc) => {
            let bare: Vec<BrushDef> = doc.brushes().filter(|(_, b)| b.uid == 0).map(|(_, b)| b.clone()).collect();
            let ids: Vec<BrushId> = doc.brushes().filter(|(_, b)| b.uid == 0).map(|(id, _)| id).collect();
            for (id, def) in ids.into_iter().zip(bare) {
                doc.sync_brush(id, BrushDef { uid: new_uid(), ..def });
            }
            (doc, None)
        }
        Err(err) => {
            // испорченный файл не затирается: его можно восстановить вручную
            let _ = std::fs::rename(path, path.with_extension("broken.udt"));
            (defaults(), Some(err.to_string()))
        }
    }
}

/// Одна и та же картинка: общий буфер или одинаковый файл.
fn same_image(a: &ImageAsset, b: &ImageAsset) -> bool {
    std::sync::Arc::ptr_eq(&a.source, &b.source) || a.source == b.source
}

/// Картинка кисти в документе `to`: имеющаяся или перенесённая.
fn carry_image(from: &Document, to: &mut Document, image: ImageId) -> Option<ImageId> {
    let asset = from.image(image)?;
    let found = to.images().find(|(_, a)| same_image(a, asset)).map(|(id, _)| id);
    Some(found.unwrap_or_else(|| to.add_image(asset.clone())))
}

/// Кисть `def` документа `from`, готовая для `to`.
fn carry(from: &Document, to: &mut Document, def: &BrushDef) -> BrushDef {
    match def.kind.image().and_then(|image| carry_image(from, to, image)) {
        Some(image) => def.clone().with_image(image),
        None => def.clone(),
    }
}

/// Кисть, какой её видит рисунок: звезда — дело библиотеки.
fn unstarred(def: &BrushDef) -> BrushDef {
    BrushDef { starred: false, ..def.clone() }
}

/// Копия кисти `def` библиотеки в рисунке: имеющаяся с теми же настройками или новая.
fn copy_into(library: &Document, doc: &mut Document, def: &BrushDef) -> BrushId {
    let def = unstarred(&carry(library, doc, def));
    let found = doc.brushes().find(|(_, b)| b.uid == def.uid && b.kind == def.kind).map(|(id, _)| id);
    found.unwrap_or_else(|| doc.add_brush(def))
}

impl BrushLibrary {
    /// Начинает читать библиотеку в фоне: с сотней картинок это заметная доля секунды.
    #[must_use]
    pub fn open(ctx: &egui::Context) -> Self {
        let path = crate::config::own_dir().map(|d| d.join(FILE));
        let (send, receive) = channel();
        let (file, ctx) = (path.clone(), ctx.clone());
        std::thread::spawn(move || {
            let _ = send.send(file.as_deref().map_or_else(|| (defaults(), None), read));
            ctx.request_repaint();
        });
        Self {
            doc: empty(),
            history: History::default(),
            chosen: None,
            turn: false,
            path,
            loading: Some(receive),
            changed: None,
            writing: None,
        }
    }

    #[must_use]
    pub const fn doc(&self) -> &Document {
        &self.doc
    }

    #[must_use]
    pub const fn is_loading(&self) -> bool {
        self.loading.is_some()
    }

    /// История списка, если отмена сейчас относится к нему.
    #[must_use]
    pub const fn active_history(&self) -> Option<&History> {
        if self.turn { Some(&self.history) } else { None }
    }

    #[must_use]
    pub fn by_uid(&self, uid: u64) -> Option<BrushId> {
        self.doc.brushes().find(|(_, b)| uid != 0 && b.uid == uid).map(|(id, _)| id)
    }

    /// Картинка новой кисти.
    pub fn add_image(&mut self, asset: ImageAsset) -> ImageId {
        self.doc.add_image(asset)
    }

    /// Правка рисунка: следующая отмена — его.
    pub const fn yield_turn(&mut self) {
        self.turn = false;
    }

    pub fn seal(&mut self) {
        self.history.seal();
    }

    pub fn set_folder_open(&mut self, index: usize, open: bool) {
        self.doc.set_brush_folder_open(index, open);
        self.changed = Some(Instant::now());
    }

    fn write(&mut self) {
        let Some(path) = self.path.clone() else { return };
        self.changed = None;
        let doc = self.doc.clone();
        self.writing = Some(std::thread::spawn(move || {
            if let Some(dir) = path.parent() {
                std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
            }
            ud_io::save_library(&doc, &path).map_err(|e| e.to_string())
        }));
    }

    /// Дописывает библиотеку при выходе.
    pub fn finish(&mut self) {
        if let Some(job) = self.writing.take() {
            let _ = job.join();
        }
        if self.changed.is_some() {
            self.write();
            if let Some(Ok(Err(err))) = self.writing.take().map(JoinHandle::join) {
                log::error!("библиотека кистей: {err}");
            }
        }
    }

    /// Настройки кистей по ключам — чтобы узнать, что изменила команда или отмена.
    fn defs(&self) -> HashMap<u64, BrushDef> {
        self.doc.brushes().map(|(_, b)| (b.uid, unstarred(b))).collect()
    }
}

impl UDrawApp {
    /// Каждый кадр: подхватывает прочитанную библиотеку и пишет изменённую.
    pub(crate) fn tick_library(&mut self, ctx: &egui::Context) {
        if let Some((doc, error)) = self.library.loading.as_ref().and_then(|r| r.try_recv().ok()) {
            self.library.loading = None;
            self.library.doc = doc;
            self.adopt_brushes();
            if let Some(err) = error {
                self.error(tf("Не удалось прочитать библиотеку кистей: {}", &[&err]));
            }
        }
        if self.library.writing.as_ref().is_some_and(JoinHandle::is_finished)
            && let Some(Ok(Err(err))) = self.library.writing.take().map(JoinHandle::join)
        {
            self.error(tf("Не удалось сохранить библиотеку кистей: {}", &[&err]));
        }
        if let Some(at) = self.library.changed {
            let left = SAVE_DELAY.saturating_sub(at.elapsed());
            if left.is_zero() && self.library.writing.is_none() {
                self.library.write();
            }
            ctx.request_repaint_after(left.max(Duration::from_millis(50)));
        }
    }

    /// Команды над библиотекой одним шагом её истории.
    pub(crate) fn edit_library(&mut self, commands: Vec<Box<dyn Command>>, group: Option<GroupKey>) {
        let before = self.library.defs();
        let library = &mut self.library;
        if let Err(err) = library.history.execute_all(&mut library.doc, commands, group) {
            self.error(tf("Не удалось изменить кисти: {}", &[&err]));
        }
        self.library.turn = true;
        self.library_changed(&before);
    }

    /// Правка кисти ползунком: до отпускания — один шаг.
    pub(crate) fn edit_library_live(&mut self, command: Box<dyn Command>) {
        let group = self.live_group();
        self.edit_library(vec![command], Some(group));
    }

    /// Отмена или повтор в списке кистей, если последним правили его. `false` — очередь рисунка.
    pub(crate) fn step_library(&mut self, back: bool) -> bool {
        if !self.library.turn {
            return false;
        }
        let before = self.library.defs();
        let library = &mut self.library;
        let done = if back { library.history.undo(&mut library.doc) } else { library.history.redo(&mut library.doc) };
        match done {
            Ok(true) => self.library_changed(&before),
            Ok(false) if back => self.library.turn = false,
            Ok(false) => return false,
            Err(err) => self.error(tf("Не удалось изменить кисти: {}", &[&err])),
        }
        self.library.turn
    }

    /// Что отменит Ctrl+Z.
    pub(crate) fn undo_label(&self) -> Option<&str> {
        self.library.active_history().and_then(History::undo_label).or_else(|| self.doc.history.undo_label())
    }

    /// Что повторит Ctrl+Shift+Z.
    pub(crate) fn redo_label(&self) -> Option<&str> {
        self.library.active_history().and_then(History::redo_label).or_else(|| self.doc.history.redo_label())
    }

    /// Рисунок повторяет изменённые кисти, файл библиотеки ждёт записи.
    fn library_changed(&mut self, before: &HashMap<u64, BrushDef>) {
        self.library.changed = Some(Instant::now());
        let now = self.library.doc.brushes().map(|(_, b)| unstarred(b));
        let changed: Vec<BrushDef> = now.filter(|b| before.get(&b.uid) != Some(b)).collect();
        let doc = &mut self.doc.doc;
        let used = doc.used_brushes();
        let mut visible = false;
        for def in changed {
            let copies: Vec<(BrushId, Option<ImageId>)> =
                doc.brushes().filter(|(_, b)| b.uid == def.uid).map(|(id, b)| (id, b.kind.image())).collect();
            for (id, image) in copies {
                visible |= used.contains(&id);
                let def = def.clone();
                doc.sync_brush(id, image.map_or_else(|| def.clone(), |image| def.clone().with_image(image)));
            }
        }
        if visible {
            self.doc.mark_meta_dirty();
        }
        if self.library.chosen.is_some_and(|uid| self.library.by_uid(uid).is_none()) {
            self.library.chosen = None;
            self.settings.brush = None;
        }
    }

    /// Кисть библиотеки в рисунке: копия, на которую ссылаются обводки.
    pub(crate) fn brush_in_doc(&mut self, id: BrushId) -> Option<BrushId> {
        let def = self.library.doc.brush(id)?;
        Some(copy_into(&self.library.doc, &mut self.doc.doc, def))
    }

    /// После смены рисунка: его кисти без ключа, такие же, как в библиотеке, связываются с ней,
    /// а кисть новых обводок получает копию.
    pub(crate) fn adopt_brushes(&mut self) {
        let library = &self.library.doc;
        let doc = &mut self.doc.doc;
        let image_of = |doc: &Document, b: &BrushDef| b.kind.image().and_then(|i| doc.image(i).cloned());
        let mut links = Vec::new();
        for (id, brush) in doc.brushes().filter(|(_, b)| b.uid == 0) {
            let image = image_of(doc, brush);
            let same = library.brushes().find(|(_, b)| {
                let kind = brush.kind.image().map_or_else(|| b.kind.clone(), |i| (*b).clone().with_image(i).kind);
                let images = match (&image, &image_of(library, b)) {
                    (Some(a), Some(b)) => same_image(a, b),
                    (None, None) => true,
                    _ => false,
                };
                kind == brush.kind && images && (image.is_none() || b.name == brush.name)
            });
            links.extend(same.map(|(_, b)| (id, BrushDef { uid: b.uid, ..brush.clone() })));
        }
        for (id, def) in links {
            doc.sync_brush(id, def);
        }
        let chosen = self.library.chosen.and_then(|uid| self.library.by_uid(uid));
        self.settings.brush = chosen.and_then(|id| self.brush_in_doc(id));
    }

    /// Кисти рисунка, которых нет в библиотеке: из старых и чужих файлов.
    pub(crate) fn file_brushes(&self) -> Vec<BrushId> {
        let used: BTreeSet<BrushId> = self.doc.doc.used_brushes();
        self.doc
            .doc
            .brushes()
            .filter(|(id, b)| (b.uid == 0 || used.contains(id)) && self.library.by_uid(b.uid).is_none())
            .map(|(id, _)| id)
            .collect()
    }

    /// Кисть рисунка, перенесённая для библиотеки. Копия в рисунке получает тот же ключ.
    pub(crate) fn brush_for_library(&mut self, id: BrushId) -> Option<BrushDef> {
        let mut def = self.doc.doc.brush(id)?.clone();
        if def.uid == 0 {
            def.uid = new_uid();
            self.doc.doc.sync_brush(id, def.clone());
        }
        Some(carry(&self.doc.doc, &mut self.library.doc, &def))
    }
}

/// Кисть библиотеки с новым ключом.
#[must_use]
pub fn fresh(def: BrushDef) -> BrushDef {
    BrushDef { uid: new_uid(), ..def }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ud_model::{BrushKind, Pixels};

    fn library() -> (Document, BrushId) {
        let mut doc = empty();
        let px = Pixels::new(1, 1, vec![0, 0, 0, 255]).unwrap();
        let image = doc.add_image(ImageAsset::new("p", "png", vec![1, 2, 3].into(), px));
        let id = doc.add_brush(fresh(BrushDef::new("Мел", BrushKind::default_stamp(image, (1, 1)))));
        (doc, id)
    }

    #[test]
    fn document_gets_one_copy_with_its_own_image() {
        let (library, id) = library();
        let def = library.brush(id).unwrap();
        let mut doc = Document::default();
        doc.add_image(ImageAsset::new("чужая", "png", vec![9].into(), Pixels::new(1, 1, vec![0; 4]).unwrap()));
        let copy = copy_into(&library, &mut doc, def);
        assert_eq!(copy_into(&library, &mut doc, def), copy, "второй раз — та же копия");
        let image = doc.brush(copy).unwrap().kind.image().unwrap();
        assert_eq!(doc.image(image).unwrap().name, "p");
        assert_eq!(doc.brush(copy).unwrap().uid, def.uid);
    }

    #[test]
    fn broken_file_is_kept_aside() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(FILE);
        assert!(read(&path).1.is_none(), "нет файла — кисти по умолчанию");
        std::fs::write(&path, b"junk").unwrap();
        let (doc, error) = read(&path);
        assert!(error.is_some() && doc.brushes().count() == 2);
        assert!(!path.exists() && dir.path().join("brushes.broken.udt").exists());
    }

    #[test]
    fn library_file_keeps_unused_brushes_and_keys() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(FILE);
        let mut doc = empty();
        let id = doc.add_brush(fresh(BrushDef::new("Перо", BrushKind::default_calligraphic())));
        ud_io::save_library(&doc, &path).unwrap();
        let (back, _) = read(&path);
        assert_eq!(back.brush(id), doc.brush(id));
    }
}
