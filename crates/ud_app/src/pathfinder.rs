//! «Обработка контуров»: объединение, вычитание, пересечение и исключение
//! выделенных фигур — секция в «Свойствах» и подменю в «Правке» и на холсте.

use crate::app::UDrawApp;
use crate::i18n::tr;
use crate::icons;
use crate::toolbox::ToolKind;
use crate::widgets;
use eframe::egui::{self, ImageSource};
use ud_model::command::{AddNode, RemoveNode, SetStyle};
use ud_model::{Node, NodeId, Style};
use ud_tools::{BoolOp, InputEvent, PathEditError, PathfinderError, ToolKey};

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
    /// Ножницы: инструмент «Узлы» разрезает контур в выбранном узле.
    pub(crate) fn split_at_node(&mut self) {
        if self.tools.kind() == ToolKind::Nodes {
            self.dispatch_to_tool(&[InputEvent::Key(ToolKey::Split)]);
        } else {
            self.error(tr(PathEditError::NoNode.message()));
        }
    }

    /// «Соединить»: два выбранных узла контура или два выделенных открытых контура.
    pub(crate) fn join_paths(&mut self) {
        if self.tools.kind() == ToolKind::Nodes {
            self.dispatch_to_tool(&[InputEvent::Key(ToolKey::Join)]);
            return;
        }
        match ud_tools::path_edit::join_commands(&self.doc.doc, &self.selection) {
            Ok(commands) => {
                self.execute_all(commands, None);
                self.selection.retain(|&id| self.doc.doc.node(id).is_some());
            }
            Err(err) => self.error(tr(err.message())),
        }
    }

    /// Сколько выделенных фигур можно обработать.
    fn pathfinder_ready(&self) -> bool {
        self.selected_shapes().iter().filter(|&&id| self.doc.doc.is_editable(id)).count() >= 2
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
        let added = self.all_shapes().into_iter().filter(|id| !before.contains(id)).collect();
        self.select(added);
    }

    /// Есть ли среди выделенных фигур с обводкой, которую можно превратить в объект.
    fn outline_ready(&self) -> bool {
        self.selected_shapes()
            .iter()
            .any(|&id| self.doc.doc.is_editable(id) && ud_scene::stroke_area(&self.doc.doc, id).is_some())
    }

    /// «Обводку в объект»: обводка каждой выделенной фигуры становится отдельной фигурой
    /// с заливкой цветом обводки прямо над ней. Фигура с заливкой остаётся без обводки,
    /// линия без заливки заменяется объектом.
    pub(crate) fn outline_stroke(&mut self) {
        let doc = &self.doc.doc;
        let mut commands: Vec<Box<dyn ud_model::Command>> = Vec::new();
        for id in self.selected_shapes() {
            let (Some((_, style)), true) = (doc.shape(id), doc.is_editable(id)) else { continue };
            let Some(stroke) = style.stroke.clone() else { continue };
            let Some((geometry, fill_rule)) =
                ud_scene::stroke_area(doc, id).and_then(|a| ud_tools::pathfinder::clean_area(&a))
            else {
                continue;
            };
            let Some((parent, index)) = doc.position_of(id) else { continue };
            let name = doc.node(id).map_or_else(String::new, |n| n.name.clone());
            let outlined = Style { fill: Some(stroke.paint), fill_rule, stroke: None };
            commands.push(Box::new(AddNode::new(
                "обводка в объект",
                Node::shape(name, geometry, outlined),
                parent,
                Some(index + 1),
            )));
            if style.fill.is_some() {
                commands.push(Box::new(SetStyle::new(id, Style { stroke: None, ..style.clone() })));
            } else {
                commands.push(Box::new(RemoveNode::new(id)));
            }
        }
        if commands.is_empty() {
            self.error(tr("Выделите фигуру с обводкой"));
            return;
        }
        let before = self.all_shapes();
        self.execute_all(commands, None);
        let added = self.all_shapes().into_iter().filter(|id| !before.contains(id)).collect();
        self.select(added);
    }

    fn all_shapes(&self) -> Vec<NodeId> {
        let doc = &self.doc.doc;
        doc.layers().iter().flat_map(|&l| doc.shapes_in(l)).collect()
    }
}

/// Пункты подменю для меню «Правка» и правой кнопки на холсте.
pub fn menu_items(app: &mut UDrawApp, ui: &mut egui::Ui) {
    let nodes = app.tools.kind() == ToolKind::Nodes;
    if ui.add_enabled(nodes, egui::Button::new(tr("Разрезать в узле")).shortcut_text("C")).clicked() {
        app.split_at_node();
        ui.close();
    }
    if ui
        .add_enabled(nodes || app.has_selection(), egui::Button::new(tr("Соединить")).shortcut_text("Ctrl+J"))
        .clicked()
    {
        app.join_paths();
        ui.close();
    }
    if ui.add_enabled(app.outline_ready(), egui::Button::new(tr("Обводку в объект"))).clicked() {
        app.outline_stroke();
        ui.close();
    }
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
        |ui| {
            uare_ui::controls::help(ui, tr("Результат берёт оформление верхней фигуры, при вычитании — нижней"));
        },
        |ui| {
            ui.horizontal(|ui| {
                for op in BoolOp::ALL {
                    let (icon, text) = describe(op);
                    if widgets::icon_button(ui, icon, true, tr(text)).clicked() {
                        chosen = Some(op);
                    }
                }
            });
        },
    );
    if let Some(op) = chosen {
        app.apply_pathfinder(op);
    }
}
