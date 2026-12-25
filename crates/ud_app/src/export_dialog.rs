//! Окно «Экспорт»: общий каркас `uare-ui` (как в UKeyAnimate) с четырьмя вкладками.
//! Рабочая область — весь рисунок одной картинкой; слои — по файлу на слой в папку;
//! выделенное — объекты холста или слои из панели. Кадр у всех — рабочая область
//! («Обрезка») или границы рисунка; UKeyAnimate — `.ukey` и папка частей. У каждой вкладки свои
//! настройки и своё «Куда». Окно открывают «Файл → Экспорт…» (Ctrl+E), правая кнопка
//! на холсте и по слою; Ctrl+Shift+E повторяет последний экспорт без окна.

use crate::app::UDrawApp;
use crate::i18n::tr;
use crate::widgets;
use eframe::egui;
use std::path::{Path, PathBuf};
use uare_ui::export::{Action, Dest, Tab};
use ud_export::image::{MAX_PADDING, SCALE_RANGE, nodes_bounds};
use ud_export::{Exporter, FileFormat, ImageOptions, ImageTarget, UkeyExporter, export_images};
use ud_model::{Document, Node, NodeId};

/// Вкладка окна.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ExportKind {
    Artboard,
    Layers,
    Selection,
    Ukey,
}

impl ExportKind {
    const ALL: [Self; 4] = [Self::Artboard, Self::Layers, Self::Selection, Self::Ukey];

    const fn index(self) -> usize {
        self as usize
    }

    const fn label(self) -> &'static str {
        match self {
            Self::Artboard => "Рабочая область",
            Self::Layers => "Слои",
            Self::Selection => "Выделенное",
            Self::Ukey => "UKeyAnimate",
        }
    }

    const fn hint(self) -> &'static str {
        match self {
            Self::Artboard => {
                "Весь рисунок одной картинкой. «Обрезка» — по рабочей области, без неё — весь рисунок по его границам"
            }
            Self::Layers => {
                "Каждый слой отдельным файлом в папку, с манифестом layers.json. «Обрезка» — каждый размером с рабочую область, без неё — по границам слоя"
            }
            Self::Selection => {
                "По границам объектов, а с «Обрезкой» — по рабочей области, на своих местах. Несколько слоёв — по файлу на слой с его именем"
            }
            Self::Ukey => {
                "Слои — части персонажа: файл .ukey и папка картинок. Анимация в существующем файле сохраняется"
            }
        }
    }
}

/// Последний экспорт: его повторяет Ctrl+Shift+E.
#[derive(Clone, Debug)]
struct LastRun {
    kind: ExportKind,
    path: PathBuf,
    options: ImageOptions,
    separate: bool,
}

/// Кадр картинок вкладки.
#[derive(Clone, Copy, Debug, Default)]
struct Frame {
    /// По рабочей области; у вкладки самой рабочей области это `Canvas::export_canvas`.
    crop: bool,
    background: bool,
}

/// Состояние окна между кадрами; настройки живут до конца сеанса.
#[derive(Debug)]
pub struct ExportDialog {
    pub(crate) open: bool,
    kind: ExportKind,
    /// Выделенное на момент открытия: объекты холста или слои панели.
    nodes: Vec<NodeId>,
    options: ImageOptions,
    /// «Обрезка» и «Фон» — у каждой вкладки свои.
    frames: [Frame; 4],
    separate: bool,
    /// «Куда» у каждой вкладки.
    dest: [String; 4],
    /// Габариты выделенного по ревизии документа: окно не строит сцену каждый кадр.
    bounds_cache: Option<(u64, Option<ud_model::kurbo::Rect>)>,
    /// Что будет записано — рисуется в фоне при каждой смене настроек.
    preview: uare_ui::export::Preview,
    last: Option<LastRun>,
}

impl Default for ExportDialog {
    fn default() -> Self {
        Self {
            open: false,
            kind: ExportKind::Artboard,
            nodes: Vec::new(),
            options: ImageOptions::default(),
            // с фоном — только рабочая область: слои и объекты обычно нужны на прозрачном
            frames: ExportKind::ALL.map(|k| Frame { crop: false, background: k == ExportKind::Artboard }),
            separate: false,
            dest: Default::default(),
            bounds_cache: None,
            preview: uare_ui::export::Preview::default(),
            last: None,
        }
    }
}

impl ExportDialog {
    /// Окно закрывается при смене вкладки документа: выделенное принадлежит прежнему документу.
    pub fn close(&mut self) {
        self.open = false;
        self.nodes.clear();
        self.bounds_cache = None;
        self.last = None;
    }

    fn target(&self) -> ImageTarget {
        match self.kind {
            ExportKind::Artboard => ImageTarget::Artboard,
            ExportKind::Layers => ImageTarget::Layers,
            ExportKind::Selection => {
                ImageTarget::Nodes { ids: self.nodes.clone(), separate: self.separate && self.nodes.len() > 1 }
            }
            // части .ukey — все слои по своему рисунку, как их запишет экспорт
            ExportKind::Ukey => ImageTarget::Layers,
        }
    }

    /// Настройки картинок вкладки: у UKeyAnimate свои, без масштаба и полей.
    fn image_options(&self) -> ImageOptions {
        match self.kind {
            ExportKind::Ukey => ImageOptions {
                scale: 1.0,
                padding: 0,
                background: false,
                visible_only: false,
                crop: false,
                format: FileFormat::Png,
            },
            _ => {
                let Frame { crop, background } = self.frames[self.kind.index()];
                ImageOptions { crop, background, ..self.options }
            }
        }
    }

    /// Расширение в «Куда» следует за форматом на всех вкладках картинок.
    fn follow_format(&mut self) {
        let ext = self.options.format.ext();
        for kind in [ExportKind::Artboard, ExportKind::Selection] {
            let folder = kind == ExportKind::Selection && self.separate && self.nodes.len() > 1;
            let slot = &mut self.dest[kind.index()];
            if !folder && !slot.trim().is_empty() {
                *slot = with_extension(PathBuf::from(slot.trim()), ext).display().to_string();
            }
        }
    }

    fn dest_kind(&self) -> Dest {
        match self.kind {
            ExportKind::Layers => Dest::Folder,
            ExportKind::Selection if self.separate && self.nodes.len() > 1 => Dest::Folder,
            _ => Dest::File,
        }
    }

    /// Во сколько раз уменьшать картинки предпросмотра: по самой большой из них.
    fn preview_factor(&mut self, doc: &Document) -> f64 {
        let scale = self.image_options().scale;
        let side = match self.kind {
            ExportKind::Selection if !self.frames[self.kind.index()].crop => {
                let bounds = match self.bounds_cache {
                    Some((revision, bounds)) if revision == doc.revision() => bounds,
                    _ => {
                        let bounds = nodes_bounds(doc, &self.nodes);
                        self.bounds_cache = Some((doc.revision(), bounds));
                        bounds
                    }
                };
                bounds.map_or(1.0, |b| b.width().max(b.height()) * scale)
            }
            _ => f64::from(doc.canvas.width.max(doc.canvas.height)) * scale,
        };
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let side = side.round().clamp(1.0, f64::from(u32::MAX)) as u32;
        f64::from(uare_ui::export::preview_scale(side))
    }

    /// Предпросмотр по текущим настройкам; тот же набор настроек повторно не рисуется.
    fn request_preview(&mut self, doc: &Document, uid: u64, doc_name: &str) {
        let o = self.image_options();
        let key = uare_ui::export::key(&(
            uid,
            doc.revision(),
            self.kind as u8,
            &self.nodes,
            self.separate,
            o.scale.to_bits(),
            o.padding,
            o.background,
            o.visible_only,
            o.crop,
            o.format.ext(),
        ));
        let target = self.target();
        let factor = self.preview_factor(doc);
        // файл ещё не выбран — подписываем именем документа
        let single = Some(file_name(&self.dest[self.kind.index()]))
            .filter(|n| !n.is_empty())
            .unwrap_or_else(|| format!("{doc_name}.{}", self.options.format.ext()));
        let ukey = self.kind == ExportKind::Ukey;
        self.preview.request(key, || {
            let doc = doc.clone();
            Box::new(move || preview_images(&doc, &target, &o, factor, &single, ukey))
        });
    }
}

/// Имя файла из строки «Куда» (для подписи в предпросмотре).
fn file_name(dest: &str) -> String {
    Path::new(dest.trim()).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
}

/// Картинки экспорта в уменьшенном размере (`factor` ≤ 1) для предпросмотра.
/// Работает со снимком документа — зовётся из фонового потока.
fn preview_images(
    doc: &Document,
    target: &ImageTarget,
    opts: &ImageOptions,
    factor: f64,
    single_name: &str,
    ukey: bool,
) -> uare_ui::export::Output {
    let plan =
        ud_export::plan(doc, target, opts, factor).map_err(|e| crate::i18n::tr_msg(&e.to_string()).into_owned())?;
    // Кадр по рабочей области — ровно её размер, остальное считаем обратно.
    let exact = if matches!(target, ImageTarget::Artboard) { doc.canvas.export_canvas } else { opts.crop };
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let real = |v: u32, canvas: u32| {
        if exact {
            (f64::from(canvas) * opts.scale).round().max(1.0) as u32
        } else {
            (f64::from(v) / factor).round().max(1.0) as u32
        }
    };
    Ok(plan
        .images
        .into_iter()
        .map(|p| {
            let [w, h] = p.image.size();
            let size = [real(w, doc.canvas.width), real(h, doc.canvas.height)];
            let name = if ukey {
                // часть персонажа подписывается именем слоя
                format!("{}.png", p.name)
            } else if target.writes_folder() || single_name.is_empty() {
                p.file
            } else {
                single_name.to_owned()
            };
            let pixels = egui::ColorImage::from_rgba_premultiplied([w as usize, h as usize], p.image.pixmap.data());
            uare_ui::export::Rendered { name, size, approx: factor < 1.0 && !exact, frames: vec![pixels], fps: 0.0 }
        })
        .collect())
}

/// Пункт меню, открывающий окно на вкладке.
pub fn menu_item(app: &mut UDrawApp, ui: &mut egui::Ui, text: &str, kind: ExportKind, nodes: Vec<NodeId>) {
    let enabled = kind != ExportKind::Selection || !nodes.is_empty();
    if uare_ui::menu::item_if(ui, enabled, tr(text), "").clicked() {
        app.open_export(Some(kind), nodes);
    }
}

/// Окно экспорта.
pub fn window(app: &mut UDrawApp, ctx: &egui::Context) {
    if !app.export_dialog.open {
        return;
    }
    // Удалённые после открытия узлы (отмена, удаление) из экспорта выпадают.
    {
        let doc = &app.doc.doc;
        app.export_dialog.nodes.retain(|&id| doc.node(id).is_some());
        if app.export_dialog.nodes.is_empty() && app.export_dialog.kind == ExportKind::Selection {
            app.export_dialog.kind = ExportKind::Artboard;
        }
    }
    let uid = app.doc.uid();
    let doc_name = app.doc.display_name();
    let doc = &app.doc.doc;
    let dialog = &mut app.export_dialog;
    dialog.request_preview(doc, uid, &doc_name);
    let has_background = doc.canvas.background.is_some();
    // «Обрезка» рабочей области — настройка документа (`Canvas::export_canvas`), правится здесь
    let canvas = doc.canvas;
    let mut crop = canvas.export_canvas;
    let tabs: Vec<Tab<'_>> = ExportKind::ALL
        .iter()
        .map(|&k| Tab {
            label: tr(k.label()),
            enabled: k != ExportKind::Selection || !dialog.nodes.is_empty(),
            help: tr(k.hint()),
        })
        .collect();
    let mut tab = dialog.kind.index();
    let kind = dialog.dest_kind();
    let format = dialog.options.format;
    let mut preview = std::mem::take(&mut dialog.preview);
    let mut dest = std::mem::take(&mut dialog.dest[tab]);
    let action = uare_ui::export::window(
        ctx,
        &tabs,
        &mut tab,
        &mut dest,
        kind,
        &mut preview,
        uare_ui::export::SETTINGS_NARROW_W,
        |ui, _| {
            settings(ui, dialog, has_background, &mut crop);
        },
    );
    if crop != canvas.export_canvas {
        app.execute(Box::new(ud_model::command::SetCanvas::new(ud_model::Canvas { export_canvas: crop, ..canvas })));
    }
    let dialog = &mut app.export_dialog;
    dialog.dest[dialog.kind.index()] = dest;
    dialog.preview = preview;
    if dialog.options.format != format {
        dialog.follow_format();
    }
    // «Каждый отдельным файлом» меняет файл на папку и обратно: путь следует за ним
    if dialog.kind == ExportKind::Selection && dialog.dest_kind() != kind {
        let now = dialog.dest_kind();
        let slot = &mut dialog.dest[ExportKind::Selection.index()];
        let path = PathBuf::from(slot.trim());
        *slot = match now {
            Dest::Folder => path.with_extension(""),
            Dest::File => with_extension(path, dialog.options.format.ext()),
        }
        .display()
        .to_string();
    }
    if tab != dialog.kind.index() {
        dialog.kind = ExportKind::ALL[tab];
        dialog.bounds_cache = None;
    }
    match action {
        Some(Action::Cancel) => app.export_dialog.open = false,
        Some(Action::Browse) => app.browse_export_dest(),
        Some(Action::Export) => {
            let d = &app.export_dialog;
            let run = LastRun {
                kind: d.kind,
                path: PathBuf::from(d.dest[d.kind.index()].trim()),
                options: d.image_options(),
                separate: d.separate,
            };
            app.run_export(run);
        }
        None => {}
    }
}

/// Колонка настроек вкладки: формат, масштаб, поля и тумблеры. Что делает вкладка — в «?»
/// заголовка окна, сколько файлов — на ленте предпросмотра.
fn settings(ui: &mut egui::Ui, dialog: &mut ExportDialog, has_background: bool, crop: &mut bool) {
    use uare_ui::export::{setting, setting_select, setting_switch};
    if dialog.kind != ExportKind::Ukey {
        let formats = FileFormat::ALL.map(|f| (f, f.label()));
        setting_select(ui, tr("Формат"), &mut dialog.options.format, &formats);
        let mut percent = dialog.options.scale * 100.0;
        let range = SCALE_RANGE.start() * 100.0..=SCALE_RANGE.end() * 100.0;
        setting(ui, tr("Масштаб"), |ui| {
            if ui.add(widgets::value_field(&mut percent, range).speed(1.0).suffix(" %")).changed() {
                dialog.options.scale = percent / 100.0;
            }
        });
    }
    if dialog.kind == ExportKind::Ukey {
        return;
    }
    let frame = &mut dialog.frames[dialog.kind.index()];
    let crop = if dialog.kind == ExportKind::Artboard { crop } else { &mut frame.crop };
    // вкл. — по рабочей области, выкл. — по границам рисунка с полями
    setting_switch(ui, tr("Обрезка"), crop);
    if !*crop {
        setting(ui, tr("Поля"), |ui| {
            ui.add(widgets::value_field(&mut dialog.options.padding, 0..=MAX_PADDING).suffix(" px"));
        });
    }
    // у холста без фона тумблер выключен, а не «включён, но недоступен»
    let mut none = false;
    ui.add_enabled_ui(has_background, |ui| {
        setting_switch(ui, tr("Фон"), if has_background { &mut frame.background } else { &mut none });
    });
    match dialog.kind {
        ExportKind::Layers => {
            setting_switch(ui, tr("Видимые"), &mut dialog.options.visible_only);
        }
        ExportKind::Selection if dialog.nodes.len() > 1 => {
            setting_switch(ui, tr("Раздельно"), &mut dialog.separate);
        }
        _ => {}
    }
}

impl UDrawApp {
    /// Открывает окно на вкладке `kind` (по умолчанию — на прошлой); `nodes` — выделенное.
    pub(crate) fn open_export(&mut self, kind: Option<ExportKind>, nodes: Vec<NodeId>) {
        self.finish_tool();
        let defaults = ExportKind::ALL.map(|k| self.default_dest(k, &nodes));
        let d = &mut self.export_dialog;
        let kind = kind.unwrap_or(d.kind);
        d.kind = if kind == ExportKind::Selection && nodes.is_empty() { ExportKind::Artboard } else { kind };
        // несколько слоёв (выбранных в «Слоях») — по файлу на слой с именем слоя: слои
        // обычно лежат друг на друге, одной картинкой виден был бы только верхний
        let doc = &self.doc.doc;
        let several_layers = nodes.len() > 1 && nodes.iter().all(|&id| doc.node(id).is_some_and(Node::is_layer));
        if several_layers {
            d.separate = true;
        }
        d.nodes = nodes;
        d.dest = defaults;
        if d.separate && d.nodes.len() > 1 {
            let slot = &mut d.dest[ExportKind::Selection.index()];
            *slot = PathBuf::from(slot.trim()).with_extension("").display().to_string();
        }
        d.bounds_cache = None;
        d.preview = uare_ui::export::Preview::default();
        d.open = true;
    }

    /// Ctrl+Shift+E: прошлый экспорт тем же путём; если его не было — `.ukey` в запомненный
    /// файл (прежнее «Обновить в UKeyAnimate»), иначе окно.
    pub(crate) fn export_again(&mut self) {
        let last = self.export_dialog.last.clone();
        match last {
            Some(run) if run.kind != ExportKind::Selection || !self.selection.is_empty() => {
                self.export_dialog.nodes = self.selection.clone();
                self.run_export(run);
            }
            _ => match self.doc.doc.export.ukey.clone() {
                Some(path) => {
                    let run =
                        LastRun { kind: ExportKind::Ukey, path, options: ImageOptions::default(), separate: false };
                    self.run_export(run);
                }
                None => self.open_export(None, crate::layers_panel::export_nodes(self)),
            },
        }
    }

    /// Пишет экспорт в фоне по снимку документа; удачный закрывает окно и запоминается.
    fn run_export(&mut self, run: LastRun) {
        self.finish_tool();
        if run.path.as_os_str().is_empty() {
            self.error(tr("Укажите, куда записать"));
            return;
        }
        let ukey = run.kind == ExportKind::Ukey;
        if !ukey {
            let d = &mut self.export_dialog;
            (d.kind, d.options, d.separate) = (run.kind, run.options, run.separate);
            d.frames[run.kind.index()] = Frame { crop: run.options.crop, background: run.options.background };
        }
        let target = self.export_dialog.target();
        let ext = if ukey { "ukey" } else { run.options.format.ext() };
        let folder = !ukey && target.writes_folder();
        let out = if folder { run.path.clone() } else { with_extension(run.path.clone(), ext) };
        let label = if ukey { ".ukey" } else { run.options.format.label() };
        let doc = self.doc.doc.clone();
        self.jobs.run("Экспортирую…", move || {
            let result = if ukey {
                UkeyExporter::default().export(&doc, &out).map(|r| r.summary())
            } else {
                export_images(&doc, &target, &run.options, &out).map(|r| r.summary())
            };
            let result = result.map_err(|e| e.to_string());
            Box::new(move |app, _| match result {
                Ok(summary) => {
                    if ukey {
                        app.remember_ukey(&out);
                    } else {
                        app.remember_export_dir(&target, &out);
                    }
                    app.info(format!("Экспорт в {}: {summary}", out.display()));
                    // повтор без окна оставляет запомненный экспорт прежним
                    if app.export_dialog.open {
                        app.export_dialog.last = Some(run);
                        app.export_dialog.open = false;
                    }
                }
                Err(err) => app.error(format!("Экспорт {label} не удался: {err}")),
            })
        });
    }

    /// Путь `.ukey` хранится в документе: по нему повторяют экспорт.
    fn remember_ukey(&mut self, path: &Path) {
        if self.doc.doc.export.ukey.as_deref() != Some(path) {
            self.doc.doc.export.ukey = Some(path.to_owned());
            self.doc.mark_meta_dirty();
        }
    }

    /// Кнопка с папкой у «Куда»: системный диалог файла или папки.
    fn browse_export_dest(&mut self) {
        let d = &self.export_dialog;
        let i = d.kind.index();
        let current = PathBuf::from(d.dest[i].trim());
        let folder = d.dest_kind() == Dest::Folder;
        let mut picker = rfd::FileDialog::new();
        let start = if folder { Some(current.as_path()) } else { current.parent() };
        if let Some(dir) = start.filter(|p| p.is_dir()) {
            picker = picker.set_directory(dir);
        }
        let mut ext = None;
        if !folder {
            let (label, extension) = if d.kind == ExportKind::Ukey {
                (tr("Проект UKeyAnimate"), "ukey")
            } else {
                (d.options.format.label(), d.options.format.ext())
            };
            let name = current.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            picker = picker.add_filter(label, &[extension]).set_file_name(name);
            ext = Some(extension);
        }
        let pick = move |picker: rfd::FileDialog| match ext {
            Some(ext) => picker.save_file().map(|p| with_extension(p, ext)),
            None => picker.pick_folder(),
        };
        self.jobs.ask("Открываю…", picker, pick, move |path| {
            Box::new(move |app, _| app.export_dialog.dest[i] = path.display().to_string())
        });
    }

    /// «Куда» вкладки по умолчанию: прошлая папка экспорта этого документа и имя по документу.
    fn default_dest(&self, kind: ExportKind, nodes: &[NodeId]) -> String {
        let links = &self.doc.doc.export;
        let doc_dir = self.doc.path.as_deref().and_then(Path::parent).map(Path::to_owned);
        let name = self.doc.display_name();
        let path = match kind {
            ExportKind::Ukey => links.ukey.clone().or_else(|| doc_dir.as_ref().map(|d| d.join(format!("{name}.ukey")))),
            ExportKind::Layers => links.png_dir.clone().or_else(|| {
                links.image_dir.clone().or_else(|| doc_dir.clone()).map(|d| d.join(format!("{name}_layers")))
            }),
            ExportKind::Artboard | ExportKind::Selection => {
                let doc = &self.doc.doc;
                // один объект — его имя; несколько из одного слоя — имя слоя
                let common_layer = || {
                    let mut layers = nodes
                        .iter()
                        .map(|&id| if doc.node(id).is_some_and(Node::is_layer) { Some(id) } else { doc.layer_of(id) });
                    let first = layers.next().flatten()?;
                    layers.all(|l| l == Some(first)).then_some(first)
                };
                let file = match nodes {
                    [one] if kind == ExportKind::Selection => Some(*one),
                    [_, _, ..] if kind == ExportKind::Selection => common_layer(),
                    _ => None,
                }
                .and_then(|id| doc.node(id))
                .map(|n| n.name.clone())
                .filter(|n| !n.trim().is_empty())
                .unwrap_or_else(|| name.clone());
                let dir = links.image_dir.clone().or_else(|| links.png_dir.clone()).or(doc_dir);
                dir.map(|d| d.join(format!("{file}.{}", self.export_dialog.options.format.ext())))
            }
        };
        path.map(|p| p.display().to_string()).unwrap_or_default()
    }

    fn remember_export_dir(&mut self, target: &ImageTarget, out: &Path) {
        let dir = if target.writes_folder() { Some(out.to_owned()) } else { out.parent().map(Path::to_owned) };
        let links = &mut self.doc.doc.export;
        let slot = if matches!(target, ImageTarget::Layers) { &mut links.png_dir } else { &mut links.image_dir };
        if dir.is_some() && *slot != dir {
            *slot = dir;
            self.doc.mark_meta_dirty();
        }
    }
}

fn with_extension(path: PathBuf, ext: &str) -> PathBuf {
    if path.extension().is_some_and(|e| e.eq_ignore_ascii_case(ext)) { path } else { path.with_extension(ext) }
}
