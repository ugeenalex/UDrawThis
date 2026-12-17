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
        }
    }
}

impl ExportDialog {
    /// Открывает окно на нужной цели; `nodes` — выделенное, которое можно экспортировать.
    pub fn open(&mut self, kind: ExportKind, nodes: Vec<NodeId>) {
        self.kind = if kind == ExportKind::Selection && nodes.is_empty() { ExportKind::Artboard } else { kind };
        self.nodes = nodes;
        self.bounds_cache = None;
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

    /// Размер итоговой картинки в пикселях, если она одна.
    fn preview_size(&mut self, doc: &Document) -> Option<[u32; 2]> {
        let scale = self.options.scale;
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let px = |v: f64| (v * scale).round().max(1.0) as u32;
        match self.kind {
            ExportKind::Artboard => Some([px(f64::from(doc.canvas.width)), px(f64::from(doc.canvas.height))]),
            ExportKind::Layers => None,
            ExportKind::Selection => {
                if self.separate && self.nodes.len() > 1 {
                    return None;
                }
                let bounds = match self.bounds_cache {
                    Some((revision, bounds)) if revision == doc.revision() => bounds,
                    _ => {
                        let bounds = nodes_bounds(doc, &self.nodes);
                        self.bounds_cache = Some((doc.revision(), bounds));
                        bounds
                    }
                }?;
                let pad = 2 * self.options.padding;
                Some([px(bounds.width()) + pad, px(bounds.height()) + pad])
            }
        }
    }
}

/// Пункт меню, открывающий окно на цели.
pub fn menu_item(app: &mut UDrawApp, ui: &mut egui::Ui, text: &str, kind: ExportKind, nodes: Vec<NodeId>) {
    let enabled = kind != ExportKind::Selection || !nodes.is_empty();
    if ui.add_enabled(enabled, egui::Button::new(tr(text))).clicked() {
        app.export_dialog.open(kind, nodes);
        ui.close();
    }
}

/// Окно экспорта; кнопка «Экспорт…» спрашивает файл или папку и пишет картинки.
pub fn window(app: &mut UDrawApp, ctx: &egui::Context) {
    if !app.export_dialog.open {
        return;
    }
    let doc = &app.doc.doc;
    let dialog = &mut app.export_dialog;
    // Удалённые после открытия узлы (отмена, удаление) из экспорта выпадают.
    dialog.nodes.retain(|&id| doc.node(id).is_some());
    let has_background = doc.canvas.background.is_some();
    let mut open = true;
    let mut run = false;
    let mut cancel = false;
    egui::Window::new(tr("Экспорт PNG"))
        .id(egui::Id::unique("export-dialog"))
        .open(&mut open)
        .collapsible(false)
        .resizable(false)
        .min_width(420.0)
        .pivot(egui::Align2::CENTER_CENTER)
        .default_pos(ctx.content_rect().center())
        .show(ctx, |ui| {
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
            match dialog.preview_size(doc) {
                Some([w, h]) => widgets::hint(ui, &tf("Размер: {}×{} px", &[&w, &h])),
                None if dialog.kind == ExportKind::Selection && !(dialog.separate && dialog.nodes.len() > 1) => {
                    widgets::hint(ui, tr("Рисунок пуст"));
                }
                None => widgets::hint(ui, tr("Файлы будут записаны в выбранную папку")),
            }
            ui.add_space(8.0);
            // Строка кнопок фиксированной высоты: right_to_left иначе занял бы всю высоту окна.
            let row = egui::vec2(ui.available_width(), theme::ROW_HEIGHT);
            ui.allocate_ui_with_layout(row, egui::Layout::right_to_left(egui::Align::Center), |ui| {
                run = ui.button(tr("Экспорт…")).clicked();
                cancel = ui.button(tr("Отмена")).clicked();
            });
        });
    if !open || cancel {
        app.export_dialog.close();
    } else if run {
        app.export_dialog.open = false;
        app.run_image_export();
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
