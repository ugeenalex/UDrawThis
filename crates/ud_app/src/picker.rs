//! Окно выбора цвета в духе Figma: квадрат насыщенности и яркости, ползунки
//! тона и прозрачности, пипетка, поле значения (HEX по умолчанию, RGB или HSB)
//! с процентом непрозрачности, цвета документа и образцы.
//!
//! Правка применяется сразу: жест (перетаскивание, ввод в поле) — один шаг
//! истории. Окно следит за целью: смена выделения или отмена подхватывается.

use crate::app::UDrawApp;
use crate::appearance::{self, ColorTarget, EditKind};
use crate::color::{self, Hsb};
use crate::color_text::{self, ParsedColor};
use crate::i18n::{tf, tr};
use crate::icons;
use crate::theme;
use crate::widgets;
use eframe::egui::{self, Color32, Pos2, Rect, Sense, Stroke, Vec2};

/// Ширина содержимого окна.
const WIDTH: f32 = 248.0;
/// Высота квадрата насыщенности и яркости.
const SQUARE_HEIGHT: f32 = 184.0;
/// Высота полос тона и прозрачности.
const TRACK_HEIGHT: f32 = 12.0;
/// Сторона образца в сетке.
const CELL: f32 = 20.0;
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

/// Как показывать значение цвета.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ColorModel {
    #[default]
    Hex,
    Rgb,
    Hsb,
}

impl ColorModel {
    const ALL: [Self; 3] = [Self::Hex, Self::Rgb, Self::Hsb];

    const fn label(self) -> &'static str {
        match self {
            Self::Hex => "HEX",
            Self::Rgb => "RGB",
            Self::Hsb => "HSB",
        }
    }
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
    /// Цвет цели, который окно видело или применило последним; `None` — «без цвета».
    seen: Option<[f32; 4]>,
    hsb: Hsb,
    alpha: f32,
    /// Текст поля HEX, пока его правят.
    text: String,
    /// Пипетка включена: следующий щелчок по холсту берёт цвет.
    pub eyedropper: bool,
    /// Нажата «Вставить»: ближайшая вставка из буфера — для окна, даже если там не цвет.
    paste_requested: bool,
    /// Цвет изменён в окне, пипеткой или вставкой и ждёт применения.
    dirty: bool,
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
        let mut picker = Self {
            target,
            seen: shown,
            hsb: Hsb { h: 0.0, s: 0.0, b: 0.0 },
            alpha: 1.0,
            text: String::new(),
            eyedropper: false,
            paste_requested: false,
            dirty: false,
            anchor: None,
        };
        picker.load(shown.unwrap_or(fallback));
        picker
    }

    fn rgba(&self) -> [f32; 4] {
        let [r, g, b] = self.hsb.to_rgb();
        [r, g, b, self.alpha]
    }

    fn rgba8(&self) -> [u8; 4] {
        color::to_rgba8(self.rgba())
    }

    fn load(&mut self, [r, g, b, a]: [f32; 4]) {
        self.set_rgb([r, g, b]);
        self.alpha = a;
    }

    fn set_rgb(&mut self, rgb: [f32; 3]) {
        let hsb = Hsb::from_rgb(rgb);
        // У серого тон не определён — оставляем прежний, чтобы ползунок не прыгал.
        self.hsb = if hsb.s <= f32::EPSILON || hsb.b <= f32::EPSILON { Hsb { h: self.hsb.h, ..hsb } } else { hsb };
    }

    fn set_rgb8(&mut self, [r, g, b]: [u8; 3]) {
        let [r, g, b, _] = color::from_rgba8([r, g, b, 255]);
        self.set_rgb([r, g, b]);
    }

    /// Цвет из текста или буфера обмена; без альфы в тексте прозрачность остаётся прежней.
    fn set_parsed(&mut self, parsed: ParsedColor) {
        self.set_rgb8(parsed.rgb);
        if let Some(a) = parsed.alpha {
            self.alpha = f32::from(a) / 255.0;
        }
        self.dirty = true;
    }

    /// Цвет цели изменился не в окне (выделение, отмена) — показать его.
    fn sync(&mut self, shown: Option<[f32; 4]>) {
        if !self.dirty && shown != self.seen {
            if let Some(c) = shown {
                self.load(c);
            }
            self.seen = shown;
        }
    }

    /// Новый цвет для применения, если он есть.
    fn take_change(&mut self) -> Option<[f32; 4]> {
        if !std::mem::take(&mut self.dirty) {
            return None;
        }
        let rgba = self.rgba();
        self.seen = Some(rgba);
        Some(rgba)
    }

    fn ui(&mut self, ui: &mut egui::Ui, env: &mut Env<'_>) -> Vec<Action> {
        let mut actions = Vec::new();
        ui.set_width(WIDTH);
        let before = (self.hsb, self.alpha);
        self.header(ui, &mut actions);
        ui.add_space(2.0);
        self.sv_square(ui);
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            self.eyedropper_button(ui);
            ui.add_space(2.0);
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = 10.0;
                ui.add_space(2.0);
                self.hue_slider(ui);
                self.alpha_slider(ui);
            });
        });
        ui.add_space(4.0);
        self.fields(ui, env.model);
        ui.add_space(2.0);
        ui.separator();
        self.library(ui, env, &mut actions);
        if (self.hsb, self.alpha) != before {
            self.dirty = true;
        }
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
                    let frame = if self.seen.is_none() { p.accent } else { p.button_stroke };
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

    /// Квадрат насыщенности (по горизонтали) и яркости (по вертикали).
    fn sv_square(&mut self, ui: &mut egui::Ui) {
        let (rect, response) = ui.allocate_exact_size(Vec2::new(WIDTH, SQUARE_HEIGHT), Sense::click_and_drag());
        let hue = self.hsb.h;
        color::paint_grid(ui.painter(), rect, 16, 16, |u, v| {
            color::color32_rgb(Hsb { h: hue, s: u, b: 1.0 - v }.to_rgb())
        });
        if let Some(pos) = response.interact_pointer_pos() {
            let t = (pos - rect.min) / rect.size();
            self.hsb.s = t.x.clamp(0.0, 1.0);
            self.hsb.b = 1.0 - t.y.clamp(0.0, 1.0);
        }
        let marker = rect.min + Vec2::new(self.hsb.s, 1.0 - self.hsb.b) * rect.size();
        let painter = ui.painter_at(rect.expand(8.0));
        knob(&painter, marker, color::color32_rgb(self.hsb.to_rgb()));
    }

    /// Пипетка: включённая подсвечена, щелчок по холсту берёт цвет.
    fn eyedropper_button(&mut self, ui: &mut egui::Ui) {
        let p = theme::palette(ui.ctx());
        let (rect, response) = ui.allocate_exact_size(Vec2::splat(30.0), Sense::click());
        if self.eyedropper {
            ui.painter().rect_filled(rect, 4.0, p.selection);
        }
        widgets::paint_icon_button(ui, rect, icons::EYEDROPPER, true, true, &response);
        if response.on_hover_text(tr("Пипетка: щёлкните по холсту (Esc — отмена)")).clicked()
        {
            self.eyedropper = !self.eyedropper;
        }
    }

    /// Полоса тона.
    fn hue_slider(&mut self, ui: &mut egui::Ui) {
        let (rect, response) = track(ui);
        color::paint_grid(ui.painter(), rect, 36, 1, |u, _| {
            color::color32_rgb(Hsb { h: 360.0 * u, s: 1.0, b: 1.0 }.to_rgb())
        });
        if let Some(pos) = response.interact_pointer_pos() {
            self.hsb.h = (360.0 * (pos.x - rect.left()) / rect.width()).clamp(0.0, 359.99);
        }
        let x = rect.left() + rect.width() * self.hsb.h / 360.0;
        let painter = ui.painter_at(rect.expand(8.0));
        knob(&painter, Pos2::new(x, rect.center().y), color::color32_rgb(Hsb { s: 1.0, b: 1.0, ..self.hsb }.to_rgb()));
        response.on_hover_text(tr("Тон"));
    }

    /// Полоса прозрачности поверх шахматки.
    fn alpha_slider(&mut self, ui: &mut egui::Ui) {
        let (rect, response) = track(ui);
        color::paint_checker(ui.painter(), rect);
        let [r, g, b] = self.hsb.to_rgb();
        color::paint_grid(ui.painter(), rect, 16, 1, |u, _| color::color32([r, g, b, u]));
        if let Some(pos) = response.interact_pointer_pos() {
            self.alpha = ((pos.x - rect.left()) / rect.width()).clamp(0.0, 1.0);
        }
        let x = rect.left() + rect.width() * self.alpha;
        let painter = ui.painter_at(rect.expand(8.0));
        knob(&painter, Pos2::new(x, rect.center().y), color::color32([r, g, b, self.alpha.max(0.0)]));
        response.on_hover_text(tr("Непрозрачность"));
    }

    /// Модель (HEX/RGB/HSB), значение и процент непрозрачности в одну строку.
    fn fields(&mut self, ui: &mut egui::Ui, model: &mut ColorModel) {
        // поле непрозрачности вместе со знаком «%» справа
        const ALPHA_COLUMN: f32 = 72.0;
        // модель — сегментами во всю ширину, вместо выпадающего списка
        let opts = ColorModel::ALL.map(|m| (m, m.label()));
        uare_ui::controls::segmented_full(ui, model, &opts);
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            let value_width = ui.available_width() - ALPHA_COLUMN - ui.spacing().item_spacing.x;
            match model {
                ColorModel::Hex => self.hex_field(ui, value_width),
                ColorModel::Rgb => self.rgb_fields(ui, value_width),
                ColorModel::Hsb => self.hsb_fields(ui, value_width),
            }
            let mut percent = self.alpha * 100.0;
            let field = uare_ui::number::Number::new(&mut percent)
                .range(0.0..=100.0)
                .suffix("%")
                .max_decimals(0)
                .speed(0.5)
                .column(ALPHA_COLUMN);
            if ui.add(field).on_hover_text(tr("Непрозрачность")).changed() {
                self.alpha = percent / 100.0;
            }
        });
    }

    fn hex_field(&mut self, ui: &mut egui::Ui, width: f32) {
        let edit = egui::TextEdit::singleline(&mut self.text).font(egui::TextStyle::Monospace).hint_text("#RRGGBB");
        let response = ui
            .add_sized([width, theme::FIELD_HEIGHT], edit)
            .on_hover_text(tr("HEX или rgb(): введите или вставьте (Ctrl+V)"));
        // Короткий hex (#RGB, #RGBA) — лишь начало полного при наборе: его
        // принимаем только по завершении ввода, иначе «3A7B» успело бы задать альфу.
        let typed = response.changed() && !color_text::is_short_hex(&self.text);
        if (typed || response.lost_focus())
            && let Some(parsed) = color_text::parse(&self.text)
        {
            self.set_parsed(parsed);
        }
        // Вне ввода поле показывает текущий цвет; неверный текст откатывается.
        if !response.has_focus() {
            let [r, g, b, _] = self.rgba8();
            self.text = color_text::format_hex([r, g, b, u8::MAX]);
        }
    }

    fn rgb_fields(&mut self, ui: &mut egui::Ui, width: f32) {
        let mut rgb = self.rgba8();
        let mut changed = false;
        let cell = (width - 2.0 * ui.spacing().item_spacing.x) / 3.0;
        for (channel, name) in rgb.iter_mut().zip(["R", "G", "B"]) {
            let field = uare_ui::number::Number::new(channel).range(0..=255).prefix(name).column(cell);
            changed |= ui.add(field).on_hover_text(name).changed();
        }
        if changed {
            self.set_rgb8([rgb[0], rgb[1], rgb[2]]);
        }
    }

    fn hsb_fields(&mut self, ui: &mut egui::Ui, width: f32) {
        let cell = (width - 2.0 * ui.spacing().item_spacing.x) / 3.0;
        let field = |ui: &mut egui::Ui, v: &mut f32, max: f32, k: f32, suffix: &str, tip: &str| {
            let mut shown = *v * k;
            let drag = uare_ui::number::Number::new(&mut shown)
                .range(0.0..=max * k)
                .suffix(suffix)
                .max_decimals(0)
                .column(cell);
            if ui.add(drag).on_hover_text(tr(tip)).changed() {
                *v = shown / k;
            }
        };
        field(ui, &mut self.hsb.h, 359.0, 1.0, "°", "H — тон");
        field(ui, &mut self.hsb.s, 1.0, 100.0, "%", "S — насыщенность");
        field(ui, &mut self.hsb.b, 1.0, 100.0, "%", "B — яркость");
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
        let p = theme::palette(ui.ctx());
        let current = self.rgba8();
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = Vec2::splat(4.0);
            for (i, &rgba) in colors.iter().enumerate() {
                let (rect, response) = ui.allocate_exact_size(Vec2::splat(CELL), Sense::click());
                color::paint_swatch(ui.painter(), rect, Some(color::from_rgba8(rgba)), 2.0);
                let outline = if response.hovered() { Some(p.text) } else { (rgba == current).then_some(p.accent) };
                if let Some(c) = outline {
                    ui.painter().rect_stroke(rect, 2.0, Stroke::new(1.5, c), egui::StrokeKind::Outside);
                }
                let response = response.on_hover_text(color_text::format_hex(rgba));
                if response.clicked() {
                    self.load(color::from_rgba8(rgba));
                    self.dirty = true;
                }
                if removable {
                    response.context_menu(|ui| {
                        if ui.button(tr("Удалить образец")).clicked() {
                            actions.push(Action::RemoveSwatch(i));
                            ui.close();
                        }
                    });
                }
            }
        });
    }
}

/// Полоса ползунка во всю доступную ширину.
fn track(ui: &mut egui::Ui) -> (Rect, egui::Response) {
    let (rect, response) =
        ui.allocate_exact_size(Vec2::new(ui.available_width(), TRACK_HEIGHT), Sense::click_and_drag());
    let p = theme::palette(ui.ctx());
    ui.painter().rect_stroke(rect, 0.0, Stroke::new(1.0, p.separator), egui::StrokeKind::Outside);
    (rect, response)
}

/// Ручка ползунка и квадрата: кружок цвета в белом кольце с тёмной каймой.
fn knob(painter: &egui::Painter, center: Pos2, fill: Color32) {
    painter.circle_filled(center, 7.0, Color32::from_black_alpha(90));
    painter.circle_filled(center, 6.0, Color32::WHITE);
    painter.circle_filled(center, 4.0, fill.to_opaque());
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
    let Some(color) = crate::effects_ui::shadow_color(app, layer) else { return };
    let anchor = app.color.picker.as_ref().and_then(|p| p.anchor);
    let mut picker = ColorPicker::new(PickTarget::Shadow(layer), Some(color), color);
    picker.anchor = anchor;
    app.color.picker = Some(picker);
}

/// Открывает окно для заливки или обводки и делает её целью образцов.
pub fn open(app: &mut UDrawApp, target: ColorTarget) {
    let shown = appearance::current(app);
    app.color.target = target;
    let eyedropper = app.color.picker.as_ref().is_some_and(|p| p.eyedropper);
    let anchor = app.color.picker.as_ref().and_then(|p| p.anchor);
    let mut picker = ColorPicker::new(PickTarget::Paint(target), shown.color(target), shown.raw_color(target));
    picker.eyedropper = eyedropper;
    // сменили цель внутри окна — окно остаётся на месте
    picker.anchor = anchor;
    app.color.picker = Some(picker);
}

/// Открывает окно для опорной точки градиента.
pub fn open_stop(app: &mut UDrawApp, target: ColorTarget, index: usize) {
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
            picker.set_parsed(parsed);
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
    app.color.picker.as_ref().is_some_and(|p| p.eyedropper)
}

/// Берёт цвет холста в точке документа `pos`; прозрачность цвета не меняется.
pub fn pick_from_canvas(app: &mut UDrawApp, pos: ud_model::kurbo::Point) {
    let sample = crate::canvas_render::sample(&app.doc.doc, pos, app.canvas.view.zoom);
    let Some(picker) = &mut app.color.picker else { return };
    picker.eyedropper = false;
    match sample {
        Some(rgb) => {
            picker.set_rgb8(rgb);
            picker.dirty = true;
        }
        None => app.info(tr("Под пипеткой нет цвета")),
    }
}

/// Окно выбора цвета, если открыто.
pub fn window(app: &mut UDrawApp, ctx: &egui::Context) {
    let Some(target) = app.color.picker.as_ref().map(|p| p.target) else { return };
    // Точку градиента выбирают и на холсте: окно следует за выбранной.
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
    picker.sync(shown);
    if picker.eyedropper && ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
        picker.eyedropper = false;
    }

    let mut visible = true;
    let mut actions = Vec::new();
    let mut env = Env {
        model: &mut color_ui.model,
        library: &mut color_ui.library,
        swatches: &color_ui.swatches.colors,
        doc_colors: &doc_colors,
    };
    // всплывает рядом с тем, где щёлкнули, и закрывается щелчком в любом другом месте
    let screen = ctx.content_rect();
    let at = *picker.anchor.get_or_insert_with(|| ctx.input(|i| i.pointer.interact_pos()).unwrap_or(screen.center()));
    let (pivot, pos) = if at.x > screen.center().x {
        (egui::Align2::RIGHT_TOP, Pos2::new(at.x - 18.0, at.y - 24.0))
    } else {
        (egui::Align2::LEFT_TOP, Pos2::new(at.x + 18.0, at.y - 24.0))
    };
    let frame = egui::Frame::popup(&ctx.global_style())
        .inner_margin(egui::Margin::same(uare_ui::theme::EDGE as i8))
        .corner_radius(egui::CornerRadius::same(uare_ui::theme::WINDOW_RADIUS));
    let shown_area = egui::Area::new(egui::Id::unique("color-picker"))
        .order(egui::Order::Foreground)
        .pivot(pivot)
        .fixed_pos(pos)
        .constrain(true)
        .show(ctx, |ui| {
            frame.show(ui, |ui| {
                ui.set_width(WIDTH);
                ui.horizontal(|ui| {
                    ui.label(egui::RichText::new(tr("Цвет")).font(uare_ui::theme::title()));
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if uare_ui::icons::button(ui, uare_ui::icons::CLOSE, tr("Закрыть (Esc)")).clicked() {
                            visible = false;
                        }
                    });
                });
                ui.add_space(6.0);
                actions = picker.ui(ui, &mut env);
            });
        });
    let outside = ctx.input(|i| {
        i.pointer.any_pressed() && i.pointer.press_origin().is_some_and(|p| !shown_area.response.rect.contains(p))
    });
    if !picker.eyedropper && (outside || ctx.input(|i| i.key_pressed(egui::Key::Escape))) {
        visible = false;
    }
    let change = picker.take_change();
    let rgba8 = picker.rgba8();

    if let Some(c) = change {
        apply(app, target, Some(c), EditKind::Gesture);
    }
    for action in actions {
        match action {
            Action::Retarget(t) => open(app, t),
            Action::NoColor => {
                apply(app, target, None, EditKind::Step);
                if let Some(p) = &mut app.color.picker {
                    p.seen = None;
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
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn picker(color: [f32; 4]) -> ColorPicker {
        ColorPicker::new(PickTarget::Paint(ColorTarget::Fill), Some(color), color)
    }

    #[test]
    fn external_change_reloads_until_user_edits() {
        let mut p = picker([1.0, 0.0, 0.0, 1.0]);
        p.sync(Some([0.0, 0.0, 1.0, 0.5]));
        assert_eq!(p.rgba8(), [0, 0, 255, 128]);
        assert_eq!(p.take_change(), None);

        p.set_parsed(ParsedColor { rgb: [0, 255, 0], alpha: None });
        // Правка пользователя не затирается внешним цветом до применения.
        p.sync(Some([1.0, 1.0, 1.0, 1.0]));
        assert_eq!(p.rgba8(), [0, 255, 0, 128]);
        let applied = p.take_change().unwrap();
        assert_eq!(color::to_rgba8(applied), [0, 255, 0, 128]);
        // Применённый цвет — уже «увиденный»: повторной загрузки нет.
        p.sync(Some(applied));
        assert_eq!(p.take_change(), None);
    }

    #[test]
    fn pasted_alpha_overrides_only_when_present() {
        let mut p = picker([0.0, 0.0, 0.0, 0.25]);
        p.set_parsed(color_text::parse("#FF0000").unwrap());
        assert_eq!(p.rgba8(), [255, 0, 0, 64]);
        p.set_parsed(color_text::parse("#00FF0080").unwrap());
        assert_eq!(p.rgba8(), [0, 255, 0, 128]);
    }
}
