//! Окно «Экспорт PNG»: одна точка входа для трёх целей ([`ud_export::ImageTarget`]).
//! Рабочая область — одна картинка размером с холст; слои — по файлу на слой
//! в папку; выделенное (объекты холста или слои из панели) — по границам
//! рисунка, без учёта рабочей области. Окно открывают главное меню,
//! правая кнопка на холсте и правая кнопка по слою.

use crate::app::UDrawApp;
use crate::i18n::{tf, tr};
use crate::theme;
use crate::widgets;
use eframe::egui;
use std::path::{Path, PathBuf};
use ud_export::image::{MAX_PADDING, SCALE_RANGE, nodes_bounds};
use ud_export::{ImageOptions, ImageTarget, export_images};
use ud_model::{Document, NodeId};

/// Что выбрано в окне.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ExportKind {
    Artboard,
    Layers,
    Selection,
}

impl ExportKind {
    const ALL: [Self; 3] = [Self::Artboard, Self::Layers, Self::Selection];

    const fn label(self) -> &'static str {
        match self {
            Self::Artboard => "Рабочая область",
            Self::Layers => "Слои",
            Self::Selection => "Выделенное",
        }
    }

    const fn hint(self) -> &'static str {
        match self {
            Self::Artboard => "Одна картинка размером с рабочую область",
            Self::Layers => "Каждый слой отдельным PNG в папку, с манифестом layers.json",
            Self::Selection => "По границам объектов, рабочая область не учитывается",
        }
    }
}

/// Состояние окна между кадрами; настройки живут до конца сеанса.
#[derive(Debug)]
pub struct ExportDialog {
    open: bool,
    kind: ExportKind,
    /// Выделенное на момент открытия: объекты холста или слои панели.
    nodes: Vec<NodeId>,
    options: ImageOptions,
    separate: bool,
    /// Габариты выделенного по ревизии документа: окно не строит сцену каждый кадр.
    bounds_cache: Option<(u64, Option<ud_model::kurbo::Rect>)>,
    /// Что будет записано — рисуется в фоне при каждой смене настроек.
    preview: uare_ui::export::Preview,
}

impl Default for ExportDialog {
    fn default() -> Self {
        Self {
            open: false,
            kind: ExportKind::Artboard,
            nodes: Vec::new(),
            options: ImageOptions::default(),
            separate: false,
            bounds_cache: None,
            preview: uare_ui::export::Preview::default(),
        }
    }
}

impl ExportDialog {
    /// Открывает окно на нужной цели; `nodes` — выделенное, которое можно экспортировать.
    pub fn open(&mut self, kind: ExportKind, nodes: Vec<NodeId>) {
        self.kind = if kind == ExportKind::Selection && nodes.is_empty() { ExportKind::Artboard } else { kind };
        self.nodes = nodes;
        self.bounds_cache = None;
        self.preview = uare_ui::export::Preview::default();
        self.open = true;
    }

    /// Окно закрывается при смене вкладки: выделенное принадлежит прежнему документу.
    pub fn close(&mut self) {
        self.open = false;
        self.nodes.clear();
        self.bounds_cache = None;
    }

    fn target(&self) -> ImageTarget {
        match self.kind {
            ExportKind::Artboard => ImageTarget::Artboard,
            ExportKind::Layers => ImageTarget::Layers,
            ExportKind::Selection => {
                ImageTarget::Nodes { ids: self.nodes.clone(), separate: self.separate && self.nodes.len() > 1 }
            }
        }
    }

    /// Во сколько раз уменьшать картинки предпросмотра: по самой большой из них.
    fn preview_factor(&mut self, doc: &Document) -> f64 {
        let scale = self.options.scale;
        let side = match self.kind {
            ExportKind::Artboard | ExportKind::Layers => f64::from(doc.canvas.width.max(doc.canvas.height)) * scale,
            ExportKind::Selection => {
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
        };
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let side = side.round().clamp(1.0, f64::from(u32::MAX)) as u32;
        f64::from(uare_ui::export::preview_scale(side))
    }

    /// Предпросмотр по текущим настройкам; тот же набор настроек повторно не рисуется.
    fn request_preview(&mut self, doc: &Document, uid: u64, single_name: String) {
        let o = self.options;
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
        ));
        let target = self.target();
        let factor = self.preview_factor(doc);
        self.preview.request(key, || {
            let doc = doc.clone();
            Box::new(move || preview_images(&doc, &target, &o, factor, &single_name))
        });
    }
}

/// Картинки экспорта в уменьшенном размере (`factor` ≤ 1) для предпросмотра.
/// Работает со снимком документа — зовётся из фонового потока.
fn preview_images(
    doc: &Document,
    target: &ImageTarget,
    opts: &ImageOptions,
    factor: f64,
    single_name: &str,
) -> uare_ui::export::Output {
    let plan =
        ud_export::plan(doc, target, opts, factor).map_err(|e| crate::i18n::tr_msg(&e.to_string()).into_owned())?;
    // Рабочая область и слои без обрезки — ровно размер холста, остальное считаем обратно.
    let exact = matches!(target, ImageTarget::Artboard) || (matches!(target, ImageTarget::Layers) && !opts.crop);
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
            let name = if target.writes_folder() { p.file } else { single_name.to_owned() };
            let pixels = egui::ColorImage::from_rgba_premultiplied([w as usize, h as usize], p.image.pixmap.data());
            uare_ui::export::Rendered { name, size, approx: factor < 1.0 && !exact, frames: vec![pixels], fps: 0.0 }
        })
        .collect())
}

/// Пункт меню, открывающий окно на цели.
pub fn menu_item(app: &mut UDrawApp, ui: &mut egui::Ui, text: &str, kind: ExportKind, nodes: Vec<NodeId>) {
    let enabled = kind != ExportKind::Selection || !nodes.is_empty();
    if uare_ui::menu::item_if(ui, enabled, tr(text), "").clicked() {
        app.export_dialog.open(kind, nodes);
    }
}

/// Окно экспорта; кнопка «Экспорт…» спрашивает файл или папку и пишет картинки.
/// Слева настройки, справа — предпросмотр того, что будет записано.
pub fn window(app: &mut UDrawApp, ctx: &egui::Context) {
    if !app.export_dialog.open {
        return;
    }
    // Удалённые после открытия узлы (отмена, удаление) из экспорта выпадают.
    {
        let doc = &app.doc.doc;
        app.export_dialog.nodes.retain(|&id| doc.node(id).is_some());
    }
    let single_name = format!("{}.png", app.default_image_name(&app.export_dialog.target()));
    let uid = app.doc.uid();
    let doc = &app.doc.doc;
    let dialog = &mut app.export_dialog;
    dialog.request_preview(doc, uid, single_name);
    let has_background = doc.canvas.background.is_some();
    let mut open = true;
    let mut run = false;
    let mut cancel = false;
    // Предпросмотр рисуется рядом с настройками: на время окна он отдельно от них.
    let mut preview = std::mem::take(&mut dialog.preview);
    let files = (!preview.busy()).then(|| preview.count());
    egui::Window::new(tr("Экспорт PNG"))
        .id(egui::Id::unique("export-dialog"))
        .open(&mut open)
        .collapsible(false)
        .resizable(false)
        .pivot(egui::Align2::CENTER_CENTER)
        .default_pos(ctx.content_rect().center())
        .show(ctx, |ui| {
            uare_ui::export::columns(ui, |ui| settings(ui, dialog, has_background, files), |ui| preview.show(ui));
            ui.add_space(8.0);
            // Строка кнопок фиксированной высоты: right_to_left иначе занял бы всю высоту окна.
            let row = egui::vec2(ui.available_width(), theme::ROW_HEIGHT);
            ui.allocate_ui_with_layout(row, egui::Layout::right_to_left(egui::Align::Center), |ui| {
                run = ui.button(tr("Экспорт…")).clicked();
                cancel = ui.button(tr("Отмена")).clicked();
            });
        });
    dialog.preview = preview;
    if !open || cancel {
        app.export_dialog.close();
    } else if run {
        app.export_dialog.open = false;
        app.run_image_export();
    }
}

/// Колонка настроек: цель, масштаб, поля и флажки цели, что будет записано.
fn settings(ui: &mut egui::Ui, dialog: &mut ExportDialog, has_background: bool, files: Option<usize>) {
    ui.horizontal(|ui| {
        for kind in ExportKind::ALL {
            let enabled = kind != ExportKind::Selection || !dialog.nodes.is_empty();
            ui.add_enabled_ui(enabled, |ui| {
                if ui.selectable_value(&mut dialog.kind, kind, tr(kind.label())).changed() {
                    dialog.bounds_cache = None;
                }
            });
        }
    });
    widgets::hint(ui, tr(dialog.kind.hint()));
    ui.add_space(6.0);

    let mut percent = dialog.options.scale * 100.0;
    let range = SCALE_RANGE.start() * 100.0..=SCALE_RANGE.end() * 100.0;
    widgets::prop_row(ui, tr("Масштаб"), |ui| {
        if ui.add(widgets::value_field(&mut percent, range).speed(1.0).suffix(" %")).changed() {
            dialog.options.scale = percent / 100.0;
        }
    });
    let padding = |ui: &mut egui::Ui, options: &mut ImageOptions| {
        widgets::prop_row(ui, tr("Поля"), |ui| {
            ui.add(widgets::value_field(&mut options.padding, 0..=MAX_PADDING).suffix(" px"))
                .on_hover_text(tr("Прозрачная рамка вокруг рисунка"));
        });
    };
    match dialog.kind {
        ExportKind::Artboard => {
            ui.add_enabled_ui(has_background, |ui| {
                ui.checkbox(&mut dialog.options.background, tr("Фон холста"));
            });
        }
        ExportKind::Layers => {
            ui.checkbox(&mut dialog.options.crop, tr("Обрезать по объектам"))
                .on_hover_text(tr("Иначе каждый слой размером с рабочую область"));
            ui.checkbox(&mut dialog.options.visible_only, tr("Только видимые слои"));
            if dialog.options.crop {
                padding(ui, &mut dialog.options);
            }
        }
        ExportKind::Selection => {
            widgets::hint(ui, &tf("Выделено: {}", &[&dialog.nodes.len()]));
            padding(ui, &mut dialog.options);
            if dialog.nodes.len() > 1 {
                ui.checkbox(&mut dialog.separate, tr("Каждый отдельным файлом"));
            }
        }
    }
    ui.add_space(4.0);
    if let Some(n) = files.filter(|_| dialog.target().writes_folder()) {
        let text = if dialog.kind == ExportKind::Layers {
            tf("В папку: {} PNG + layers.json", &[&n])
        } else {
            tf("В папку: {} PNG", &[&n])
        };
        widgets::hint(ui, &text);
    }
}

impl UDrawApp {
    /// Спрашивает, куда писать, и экспортирует по настройкам окна.
    fn run_image_export(&mut self) {
        self.finish_tool();
        let dialog = &self.export_dialog;
        let target = dialog.target();
        let options = dialog.options;
        let links = &self.doc.doc.export;
        let start_dir = match dialog.kind {
            ExportKind::Layers => links.png_dir.clone().or_else(|| links.image_dir.clone()),
            _ => links.image_dir.clone().or_else(|| links.png_dir.clone()),
        };
        let mut picker = rfd::FileDialog::new();
        if let Some(dir) = &start_dir {
            picker = picker.set_directory(dir);
        }
        let out = if target.writes_folder() {
            picker.pick_folder()
        } else {
            let name = format!("{}.png", self.default_image_name(&target));
            picker.add_filter("PNG", &["png"]).set_file_name(name).save_file().map(with_png_extension)
        };
        let Some(out) = out else {
            // Передумали в диалоге файла — окно возвращается с теми же настройками.
            self.export_dialog.open = true;
            return;
        };
        match export_images(&self.doc.doc, &target, &options, &out) {
            Ok(report) => {
                self.remember_export_dir(&target, &out);
                self.info(format!("PNG в {}: {}", out.display(), report.summary()));
                self.export_dialog.close();
            }
            Err(err) => {
                self.error(format!("Экспорт PNG не удался: {err}"));
                self.export_dialog.open = true;
            }
        }
    }

    fn default_image_name(&self, target: &ImageTarget) -> String {
        let node_name = match target {
            ImageTarget::Nodes { ids, .. } if ids.len() == 1 => self.doc.doc.node(ids[0]).map(|n| n.name.clone()),
            _ => None,
        };
        node_name.filter(|n| !n.trim().is_empty()).unwrap_or_else(|| self.doc.display_name())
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

fn with_png_extension(path: PathBuf) -> PathBuf {
    if path.extension().is_some_and(|e| e.eq_ignore_ascii_case("png")) { path } else { path.with_extension("png") }
}
