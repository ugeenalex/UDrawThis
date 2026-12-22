//! Окно выбора цвета Draw: общий выбор цвета из `uare_ui::color` и то, что есть только
//! здесь, — цель (заливка или обводка, точка градиента, тень), «без цвета», буфер обмена,
//! пипетка по холсту, цвета документа и образцы.
//!
//! Правка применяется сразу: жест (перетаскивание, ввод в поле) — один шаг
//! истории. Окно следит за целью: смена выделения или отмена подхватывается.

use crate::app::UDrawApp;
use crate::appearance::{self, ColorTarget, EditKind};
use crate::color;
use crate::color_text;
use crate::i18n::{tf, tr};
use crate::icons;
use crate::theme;
use crate::widgets;
use eframe::egui::{self, Pos2, Sense, Stroke, Vec2};
pub use uare_ui::color::ColorModel;
use uare_ui::color::{CELL, Picker};

/// Сколько цветов документа показывать.
const DOC_COLORS_MAX: usize = 60;

/// Что правит окно.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PickTarget {
    /// Сплошная заливка или обводка выделения (без выделения — новых фигур).
    Paint(ColorTarget),
    /// Опорная точка градиента цели.
    Stop { target: ColorTarget, index: usize },
    /// Цвет тени в эффектах слоя.
    Shadow(ud_model::NodeId),
}

/// Какие сохранённые цвета показаны под полями.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Library {
    #[default]
    Document,
    Swatches,
}

impl Library {
    const ALL: [Self; 2] = [Self::Document, Self::Swatches];

    const fn label(self) -> &'static str {
        match self {
            Self::Document => "Цвета документа",
            Self::Swatches => "Образцы",
        }
    }
}

/// Состояние окна выбора цвета.
#[derive(Clone, Debug)]
pub struct ColorPicker {
    pub target: PickTarget,
    /// Сам выбор цвета: квадрат, полосы, поля, пипетка.
    pub core: Picker,
    /// Нажата «Вставить»: ближайшая вставка из буфера — для окна, даже если там не цвет.
    paste_requested: bool,
    /// Где щёлкнули, открывая окно: оно всплывает рядом.
    anchor: Option<Pos2>,
}

/// Что окно просит сделать, кроме смены цвета.
enum Action {
    Retarget(ColorTarget),
    NoColor,
    AddSwatch,
    RemoveSwatch(usize),
    Copy,
    Paste,
}

/// Данные приложения, которые окно показывает и правит.
struct Env<'a> {
    model: &'a mut ColorModel,
    library: &'a mut Library,
    swatches: &'a [[u8; 4]],
    doc_colors: &'a [[u8; 4]],
}

impl ColorPicker {
    #[must_use]
    pub fn new(target: PickTarget, shown: Option<[f32; 4]>, fallback: [f32; 4]) -> Self {
        Self { target, core: Picker::new(shown, fallback), paste_requested: false, anchor: None }
    }

    fn ui(&mut self, ui: &mut egui::Ui, env: &mut Env<'_>) -> Vec<Action> {
        let mut actions = Vec::new();
        self.header(ui, &mut actions);
        ui.add_space(2.0);
        self.core.body(ui, env.model, true);
        ui.add_space(2.0);
        ui.separator();
        self.library(ui, env, &mut actions);
        actions
    }

    /// Цель слева; справа «скопировать», «вставить» и «без цвета».
    fn header(&self, ui: &mut egui::Ui, actions: &mut Vec<Action>) {
        ui.horizontal(|ui| {
            match self.target {
                PickTarget::Paint(current) => {
                    for t in [ColorTarget::Fill, ColorTarget::Stroke] {
                        if ui.add(egui::Button::selectable(current == t, tr(t.label()))).clicked() && t != current {
                            actions.push(Action::Retarget(t));
                        }
                    }
                }
                PickTarget::Stop { .. } => {
                    ui.label(tr("Точка градиента"));
                }
                PickTarget::Shadow(_) => {
                    ui.label(tr("Тень"));
                }
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if let PickTarget::Paint(_) = self.target {
                    let (rect, response) = ui.allocate_exact_size(Vec2::splat(CELL), Sense::click());
                    color::paint_swatch(ui.painter(), rect.shrink(2.0), None, 2.0);
                    let p = theme::palette(ui.ctx());
                    let frame = if self.core.seen.is_none() { p.accent } else { p.button_stroke };
                    ui.painter().rect_stroke(rect.shrink(2.0), 2.0, Stroke::new(1.0, frame), egui::StrokeKind::Outside);
                    if response.on_hover_text(tr("Без цвета")).clicked() {
                        actions.push(Action::NoColor);
                    }
                }
                if widgets::icon_button(ui, icons::PASTE, true, tr("Вставить цвет из буфера (Ctrl+V)")).clicked()
                {
                    actions.push(Action::Paste);
                }
                if widgets::icon_button(ui, icons::COPY, true, tr("Скопировать HEX")).clicked() {
                    actions.push(Action::Copy);
                }
            });
        });
    }

    /// Цвета документа или образцы: выбор списка, «+» и сетка.
    fn library(&mut self, ui: &mut egui::Ui, env: &mut Env<'_>, actions: &mut Vec<Action>) {
        ui.horizontal(|ui| {
            let opts = Library::ALL.map(|l| (l, tr(l.label())));
            uare_ui::controls::segmented(ui, env.library, &opts);
            uare_ui::controls::help(
                ui,
                tr("«Цвета документа» — сплошные цвета, которые уже есть в рисунке. В «Образцы» «+» добавляет текущий цвет."),
            );
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if widgets::icon_button(ui, icons::PLUS, true, tr("Добавить цвет в образцы")).clicked()
                {
                    actions.push(Action::AddSwatch);
                }
            });
        });
        let (colors, removable) = match env.library {
            Library::Document => (env.doc_colors, false),
            Library::Swatches => (env.swatches, true),
        };
        if colors.is_empty() {
            return;
        }
        for (i, response) in self.core.swatches(ui, colors).into_iter().enumerate() {
            if removable {
                response.context_menu(|ui| {
                    if ui.button(tr("Удалить образец")).clicked() {
                        actions.push(Action::RemoveSwatch(i));
                        ui.close();
                    }
                });
            }
        }
    }
}

/// Цвет цели; внешний `None` — цели больше нет (градиент убран), окно закрывается.
fn target_color(app: &UDrawApp, target: PickTarget) -> Option<Option<[f32; 4]>> {
    match target {
        PickTarget::Paint(t) => Some(appearance::current(app).color(t)),
        PickTarget::Stop { target, index } => crate::gradient::stop_color(app, target, index).map(Some),
        PickTarget::Shadow(layer) => crate::effects_ui::shadow_color(app, layer).map(Some),
    }
}

fn apply(app: &mut UDrawApp, target: PickTarget, color: Option<[f32; 4]>, kind: EditKind) {
    match (target, color) {
        (PickTarget::Paint(t), _) => {
            let before = appearance::current(app);
            let mut edit = before;
            edit.set_color(t, color);
            appearance::apply(app, &before, &edit, kind);
        }
        (PickTarget::Stop { target, index }, Some(c)) => crate::gradient::set_stop_color(app, target, index, c),
        (PickTarget::Shadow(layer), Some(c)) => crate::effects_ui::set_shadow_color(app, layer, c),
        (PickTarget::Stop { .. } | PickTarget::Shadow(_), None) => {}
    }
}

/// Открывает окно для цвета тени слоя.
pub fn open_shadow(app: &mut UDrawApp, layer: ud_model::NodeId) {
    if reopening(app, PickTarget::Shadow(layer)) {
        return;
    }
    let Some(color) = crate::effects_ui::shadow_color(app, layer) else { return };
    let anchor = app.color.picker.as_ref().and_then(|p| p.anchor);
    let mut picker = ColorPicker::new(PickTarget::Shadow(layer), Some(color), color);
    picker.anchor = anchor;
    app.color.picker = Some(picker);
}

/// Открывает окно для заливки или обводки и делает её целью образцов.
/// Окно по этой цели только что закрыл щелчок по её же полю: не открывать снова.
fn reopening(app: &mut UDrawApp, target: PickTarget) -> bool {
    let recent = app.color.just_closed.take().is_some_and(|(t, at)| t == target && at.elapsed().as_secs_f32() < 0.6);
    recent && app.color.picker.is_none()
}

pub fn open(app: &mut UDrawApp, target: ColorTarget) {
    if reopening(app, PickTarget::Paint(target)) {
        return;
    }
    let shown = appearance::current(app);
    app.color.target = target;
    let eyedropper = app.color.picker.as_ref().is_some_and(|p| p.core.eyedropper);
    let anchor = app.color.picker.as_ref().and_then(|p| p.anchor);
    let mut picker = ColorPicker::new(PickTarget::Paint(target), shown.color(target), shown.raw_color(target));
    picker.core.eyedropper = eyedropper;
    // сменили цель внутри окна — окно остаётся на месте
    picker.anchor = anchor;
    app.color.picker = Some(picker);
}

/// Открывает окно для опорной точки градиента.
pub fn open_stop(app: &mut UDrawApp, target: ColorTarget, index: usize) {
    if reopening(app, PickTarget::Stop { target, index }) {
        return;
    }
    let Some(color) = crate::gradient::stop_color(app, target, index) else { return };
    let anchor = app.color.picker.as_ref().and_then(|p| p.anchor);
    let mut picker = ColorPicker::new(PickTarget::Stop { target, index }, Some(color), color);
    picker.anchor = anchor;
    app.color.picker = Some(picker);
}

/// Вставка из буфера обмена, пока окно открыто: цвет уходит в окно.
/// `false` — вставка не для окна (там фигуры или текст), её обработает холст.
pub fn paste(app: &mut UDrawApp, text: &str) -> bool {
    let Some(picker) = &mut app.color.picker else { return false };
    let requested = std::mem::take(&mut picker.paste_requested);
    match color_text::parse(text) {
        Some(parsed) => {
            picker.core.set_parsed(parsed);
            true
        }
        None if requested => {
            app.info(tr("В буфере обмена нет цвета"));
            true
        }
        None => false,
    }
}

/// Пипетка включена: щелчки по холсту берут цвет, а не уходят инструменту.
#[must_use]
pub fn eyedropper_active(app: &UDrawApp) -> bool {
    app.color.picker.as_ref().is_some_and(|p| p.core.eyedropper)
}

/// Берёт цвет холста в точке документа `pos`; прозрачность цвета не меняется.
pub fn pick_from_canvas(app: &mut UDrawApp, pos: ud_model::kurbo::Point) {
    let sample = crate::canvas_render::sample(&app.doc.doc, pos, app.canvas.view.zoom);
    let Some(picker) = &mut app.color.picker else { return };
    picker.core.eyedropper = false;
    match sample {
        Some(rgb) => picker.core.pick_rgb8(rgb),
        None => app.info(tr("Под пипеткой нет цвета")),
    }
}

/// Окно выбора цвета, если открыто.
pub fn window(app: &mut UDrawApp, ctx: &egui::Context) {
    let Some(target) = app.color.picker.as_ref().map(|p| p.target) else { return };
    // точку градиента выбирают и на холсте: окно следует за выбранной
    if let PickTarget::Stop { target: t, index } = target
        && let Some(active) = app.tools.gradient().active_stop()
        && active != index
    {
        open_stop(app, t, active);
    }
    let Some(target) = app.color.picker.as_ref().map(|p| p.target) else { return };
    let Some(shown) = target_color(app, target) else {
        app.color.picker = None;
        return;
    };
    let doc_colors = color::document_colors(&app.doc.doc, DOC_COLORS_MAX);
    let color_ui = &mut app.color;
    let Some(picker) = &mut color_ui.picker else { return };
    picker.core.sync(shown);
    if picker.core.eyedropper && ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
        picker.core.eyedropper = false;
    }

    let mut env = Env {
        model: &mut color_ui.model,
        library: &mut color_ui.library,
        swatches: &color_ui.swatches.colors,
        doc_colors: &doc_colors,
    };
    // всплывает рядом с тем, где щёлкнули, и закрывается щелчком в любом другом месте
    let at = *picker.anchor.get_or_insert_with(|| uare_ui::color::click_anchor(ctx));
    let keep_open = picker.core.eyedropper;
    let (actions, visible) = uare_ui::color::popup(ctx, at, keep_open, |ui| picker.ui(ui, &mut env));
    let change = picker.core.take_change();
    let rgba8 = picker.core.rgba8();

    if let Some(c) = change {
        apply(app, target, Some(c), EditKind::Gesture);
    }
    for action in actions {
        match action {
            Action::Retarget(t) => open(app, t),
            Action::NoColor => {
                apply(app, target, None, EditKind::Step);
                if let Some(p) = &mut app.color.picker {
                    p.core.seen = None;
                }
            }
            Action::AddSwatch => {
                color::add_swatch(app, rgba8);
                app.color.library = Library::Swatches;
            }
            Action::RemoveSwatch(i) => color::remove_swatch(app, i),
            Action::Copy => {
                let text = color_text::format_hex(rgba8);
                ctx.copy_text(text.clone());
                app.info(tf("Скопировано: {}", &[&text]));
            }
            Action::Paste => {
                if let Some(p) = &mut app.color.picker {
                    p.paste_requested = true;
                }
                ctx.send_viewport_cmd(egui::ViewportCommand::RequestPaste);
            }
        }
    }
    if !visible {
        app.color.picker = None;
        app.color.just_closed = Some((target, std::time::Instant::now()));
    }
}
