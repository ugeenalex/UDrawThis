//! «Обработка контуров»: объединение, вычитание, пересечение и исключение
//! выделенных фигур — секция в «Свойствах» и подменю в «Правке» и на холсте.

use crate::app::UDrawApp;
use crate::i18n::tr;
use crate::icons;
use crate::widgets;
use eframe::egui::{self, ImageSource};
use ud_model::NodeId;
use ud_tools::{BoolOp, PathfinderError};

/// Значок и подпись операции.
const fn describe(op: BoolOp) -> (ImageSource<'static>, &'static str) {
    match op {
        BoolOp::Union => (icons::UNION, "Объединить"),
        BoolOp::Subtract => (icons::SUBTRACT, "Минус верхний"),
        BoolOp::Intersect => (icons::INTERSECT, "Пересечь"),
        BoolOp::Exclude => (icons::EXCLUDE, "Исключить пересечение"),
    }
}

impl UDrawApp {
    /// Сколько выделенных фигур можно обработать.
    fn pathfinder_ready(&self) -> bool {
        self.selection.iter().filter(|&&id| self.doc.doc.is_editable(id)).count() >= 2
    }

    /// Заменяет выделенные фигуры результатом операции и выделяет его.
    pub(crate) fn apply_pathfinder(&mut self, op: BoolOp) {
        let commands = match ud_tools::pathfinder(&self.doc.doc, &self.selection, op) {
            Ok(commands) => commands,
            Err(PathfinderError::NeedTwoShapes) => {
                self.error(tr("Выделите хотя бы две фигуры"));
                return;
            }
            Err(PathfinderError::EmptyResult) => {
                self.error(tr("Результат пуст: фигуры не пересекаются"));
                return;
            }
        };
        let before: Vec<NodeId> = self.all_shapes();
        self.execute_all(commands, None);
        self.selection = self.all_shapes().into_iter().filter(|id| !before.contains(id)).collect();
    }

    fn all_shapes(&self) -> Vec<NodeId> {
        let doc = &self.doc.doc;
        doc.layers().iter().flat_map(|&l| doc.shapes_in(l)).collect()
    }
}

/// Пункты подменю для меню «Правка» и правой кнопки на холсте.
pub fn menu_items(app: &mut UDrawApp, ui: &mut egui::Ui) {
    ui.add_enabled_ui(app.pathfinder_ready(), |ui| {
        ui.menu_button(tr("Обработка контуров"), |ui| {
            for op in BoolOp::ALL {
                let (icon, text) = describe(op);
                if ui
                    .add(egui::Button::image_and_text(
                        egui::Image::new(icon).fit_to_exact_size(egui::Vec2::splat(16.0)),
                        tr(text),
                    ))
                    .clicked()
                {
                    app.apply_pathfinder(op);
                    ui.close();
                }
            }
        });
    });
}

/// Секция в «Свойствах»: видна, когда выделено две фигуры и больше.
pub fn section(app: &mut UDrawApp, ui: &mut egui::Ui) {
    if !app.pathfinder_ready() {
        return;
    }
    let mut chosen = None;
    widgets::section(
        ui,
        "pathfinder",
        tr("Обработка контуров"),
        |_| {},
        |ui| {
            ui.horizontal(|ui| {
                for op in BoolOp::ALL {
                    let (icon, text) = describe(op);
                    if widgets::icon_button(ui, icon, true, tr(text)).clicked() {
                        chosen = Some(op);
                    }
                }
            });
            widgets::hint(ui, tr("Результат берёт оформление верхней фигуры, при вычитании — нижней"));
        },
    );
    if let Some(op) = chosen {
        app.apply_pathfinder(op);
    }
}
