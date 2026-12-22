//! Панели интерфейса: меню, инструменты, слои, свойства, строка состояния.
//! Любое изменение документа отсюда идёт командой через `UDrawApp`.

use crate::app::UDrawApp;
use crate::appearance::{self, ColorTarget, EditKind};
use crate::color;

use crate::i18n::{Language, tf, tr, tr_msg};
use crate::icons;
use crate::theme::{self, Theme};
use crate::toolbox::ToolKind;
use crate::widgets;
use eframe::egui::{self, RichText, Vec2};
use std::f64::consts::FRAC_PI_2;
use uare_ui::menu::{self, MENU_W, Mark};
use uare_ui::shortcuts as sc;
use ud_model::command::SetCanvas;
use ud_model::kurbo::Affine;
use ud_model::{Canvas, Command, NodeId, Rgba, StrokeAlign};
use ud_tools::align::{Align, AlignTo};
use ud_tools::transform::{about, fit_rect, selection_bounds, snapshot, transform_snapshot};

/// Шаги масштаба интерфейса в меню «Настройки».
const UI_SCALES: [f32; 7] = [0.8, 0.9, 1.0, 1.1, 1.25, 1.5, 1.75];

/// Пункт меню в общем стиле `uare-ui`: название слева, сочетание справа.
fn menu_item(ui: &mut egui::Ui, text: &str, shortcut: &str) -> bool {
    menu::item(ui, tr(text), shortcut).clicked()
}

pub fn menu_bar(app: &mut UDrawApp, ui: &mut egui::Ui) {
    let work = app.start.is_none();
    egui::MenuBar::new().ui(ui, |ui| {
        ui.menu_button(tr("Файл"), |ui| {
            ui.set_min_width(MENU_W);
            if menu_item(ui, "Новый…", &sc::NEW.label()) {
                app.open_start();
            }
            if menu_item(ui, "Открыть…", &sc::OPEN.label()) {
                app.open_dialog();
            }
            recent_menu(app, ui);
            // на стартовом экране документа нет — команды над ним недоступны
            ui.add_enabled_ui(work, |ui| {
                ui.set_min_width(MENU_W);
                file_doc_items(app, ui);
            });
            ui.separator();
            if menu_item(ui, "Выход", &sc::QUIT.label()) {
                app.request_quit(&ui.ctx().clone());
            }
        });
        ui.add_enabled_ui(work, |ui| {
            ui.menu_button(tr("Правка"), |ui| {
                ui.set_min_width(MENU_W);
                crate::edit::history_items(app, ui);
                ui.separator();
                crate::edit::selection_items(app, ui);
            })
        });
        ui.add_enabled_ui(work, |ui| ui.menu_button(tr("Вид"), |ui| view_menu(app, ui)));
        ui.menu_button(tr("Настройки"), |ui| settings_menu(app, ui));
        ui.menu_button(tr("Справка"), |ui| {
            ui.set_min_width(MENU_W);
            if menu_item(ui, "О программе…", "") {
                app.about.show_window(ui.ctx());
            }
        });
    });
}

/// Команды «Файла» над открытым документом: закрыть, сохранить, экспорт.
fn file_doc_items(app: &mut UDrawApp, ui: &mut egui::Ui) {
    if menu_item(ui, "Закрыть вкладку", &sc::CLOSE_TAB.label()) {
        app.request_close_tab(app.tabs.active());
    }
    ui.separator();
    if menu_item(ui, "Сохранить", &sc::SAVE.label()) {
        app.save();
    }
    if menu_item(ui, "Сохранить как…", &sc::SAVE_AS.label()) {
        app.save_as();
    }
    ui.separator();
    if menu::action(ui, true, tr("Импорт…"), &sc::IMPORT).clicked() {
        app.pick_import();
    }
    if menu::action(ui, true, tr("Экспорт…"), &sc::EXPORT).clicked() {
        app.open_export(None, crate::layers_panel::export_nodes(app));
    }
    if menu::action(ui, true, tr("Повторить экспорт"), &sc::EXPORT_AGAIN).clicked() {
        app.export_again();
    }
}

/// Меню «Вид»: масштаб холста и переключатели линеек, направляющих, привязки.
fn view_menu(app: &mut UDrawApp, ui: &mut egui::Ui) {
    ui.set_min_width(MENU_W);
    if menu::row(ui, true, Mark::Space, tr("Приблизить"), &sc::ZOOM_IN.label()).clicked() {
        app.zoom_canvas(1.25);
    }
    if menu::row(ui, true, Mark::Space, tr("Отдалить"), &sc::ZOOM_OUT.label()).clicked() {
        app.zoom_canvas(0.8);
    }
    if menu::row(ui, true, Mark::Space, "100 %", &sc::ZOOM_100.label()).clicked() {
        app.zoom_canvas(1.0 / app.canvas.view.zoom);
    }
    if menu::row(ui, true, Mark::Space, tr("Вписать холст"), &sc::ZOOM_FIT.label()).clicked() {
        app.canvas.fit_requested = true;
    }
    ui.separator();
    view_toggles(app, ui);
}

/// «Недавние файлы»: имя файла, справа — папка, полный путь во всплывающей подсказке.
fn recent_menu(app: &mut UDrawApp, ui: &mut egui::Ui) {
    let mut open = None;
    let mut clear = false;
    ui.add_enabled_ui(!app.recent.is_empty(), |ui| {
        ui.menu_button(tr("Недавние файлы"), |ui| {
            ui.set_min_width(MENU_W * 1.4);
            for path in app.recent.paths() {
                let name = path.file_name().unwrap_or(path.as_os_str()).to_string_lossy();
                let dir = path.parent().map(|d| d.display().to_string()).unwrap_or_default();
                // длинную папку сокращаем с начала: важнее её конец
                let dir = match dir.char_indices().rev().nth(39) {
                    Some((i, _)) => format!("…{}", &dir[i..]),
                    None => dir,
                };
                if menu::item(ui, &name, &dir).on_hover_text(path.display().to_string()).clicked() {
                    open = Some(path.clone());
                }
            }
            ui.separator();
            clear = menu_item(ui, "Очистить список", "");
        });
    });
    if let Some(path) = open {
        app.open_path(&path);
    } else if clear {
        app.clear_recent();
    }
}

/// «Привязка»: в заголовке — общий тумблер (Ctrl+Shift+;), ниже — к чему привязывать.
/// Карандаш не привязывается никогда.
pub fn snap_section(app: &mut UDrawApp, ui: &mut egui::Ui) {
    let ctx = ui.ctx().clone();
    let mut view = app.config.view;
    let on = view.snap;
    widgets::section(
        ui,
        "snap",
        tr("Привязка"),
        |ui| {
            uare_ui::controls::switch(ui, &mut view.snap).on_hover_text(tr("Привязка (Ctrl+Shift+;)"));
            uare_ui::controls::help(
                ui,
                tr(
                    "Холст — края и центр холста; объекты — края, центры и узлы других объектов; пиксели — перемещаемое встаёт на целые пиксели, если рядом нет другой цели. Ctrl при перетаскивании — без привязки.",
                ),
            );
        },
        |ui| {
            ui.add_enabled_ui(on, |ui| {
                use uare_ui::controls::switch_row;
                switch_row(ui, tr("Направляющие"), &mut view.snap_guides);
                switch_row(ui, tr("Холст"), &mut view.snap_canvas);
                switch_row(ui, tr("Объекты"), &mut view.snap_objects);
                switch_row(ui, tr("Пиксели"), &mut view.snap_pixels);
            });
        },
    );
    app.update_config(&ctx, |c| c.view = view);
}

/// Линейки, направляющие и привязка (как в меню «Вид» UKeyAnimate).
fn view_toggles(app: &mut UDrawApp, ui: &mut egui::Ui) {
    let ctx = ui.ctx().clone();
    let mut view = app.config.view;
    menu::check(ui, &mut view.rulers, tr("Линейки"), &sc::RULERS.label());
    menu::check(ui, &mut view.guides, tr("Направляющие"), &sc::GUIDES.label());
    menu::check(ui, &mut view.lock_guides, tr("Закрепить направляющие"), "");
    menu::check(ui, &mut view.snap, tr("Привязка"), &sc::SNAP.label()).on_hover_text(tr(
        "Что именно притягивает — в разделе «Привязка» панели «Свойства». Ctrl при перетаскивании — без привязки",
    ));
    app.update_config(&ctx, |c| c.view = view);
    ui.separator();
    let any = !app.doc.doc.guides.is_empty();
    if menu::row(ui, any, Mark::Space, tr("Удалить все направляющие"), "")
        .on_hover_text(tr("Направляющая тянется из линейки, обратно в линейку — удалить"))
        .clicked()
    {
        app.doc.doc.guides = ud_model::Guides::default();
        app.doc.mark_meta_dirty();
    }
}

fn settings_menu(app: &mut UDrawApp, ui: &mut egui::Ui) {
    ui.set_min_width(MENU_W);
    let ctx = ui.ctx().clone();
    let config = app.config;
    ui.menu_button(tr("Масштаб интерфейса"), |ui| {
        ui.set_min_width(MENU_W * 0.7);
        for scale in UI_SCALES {
            let label = format!("{:.0} %", scale * 100.0);
            if menu::row(ui, true, Mark::Radio((config.ui_scale - scale).abs() < 0.01), &label, "").clicked() {
                app.update_config(&ctx, |c| c.ui_scale = scale);
            }
        }
    });
    ui.menu_button(tr("Тема"), |ui| {
        ui.set_min_width(MENU_W * 0.7);
        for (theme, name) in [(Theme::Dark, "Тёмная"), (Theme::Light, "Светлая")] {
            if menu::row(ui, true, Mark::Radio(config.theme == theme), tr(name), "").clicked() {
                app.update_config(&ctx, |c| c.theme = theme);
            }
        }
    });
    // названия языков не переводятся: каждый ищет свой
    ui.menu_button("Язык / Language", |ui| {
        ui.set_min_width(MENU_W * 0.7);
        for lang in [Language::Ru, Language::En] {
            if menu::row(ui, true, Mark::Radio(config.language == lang), lang.native_name(), "").clicked() {
                app.update_config(&ctx, |c| c.language = lang);
            }
        }
    });
    ui.separator();
    let mut tablet_x11 = config.tablet_x11;
    if menu::check(ui, &mut tablet_x11, tr("Графический планшет (XWayland)"), "")
        .on_hover_text(tr(
            "Под Wayland перо работает только через XWayland. Изменение вступит в силу после перезапуска",
        ))
        .changed()
    {
        app.update_config(&ctx, |c| c.tablet_x11 = tablet_x11);
    }
}

pub fn toolbar(app: &mut UDrawApp, ui: &mut egui::Ui) {
    ui.spacing_mut().item_spacing = Vec2::splat(4.0);
    ui.vertical_centered(|ui| {
        for kind in ToolKind::ALL {
            if matches!(kind, ToolKind::Pencil | ToolKind::Rectangle | ToolKind::Fill) {
                ui.add_space(6.0);
            }
            if widgets::tool_button(ui, kind.icon(), app.tools.kind() == kind, &kind.tooltip()).clicked() {
                app.set_tool(kind);
            }
        }
        ui.add_space(12.0);
        color::fill_stroke_squares(app, ui);
    });
}

/// «Настройки проекта» — во всплывающем разделе у полосы слева от «Свойств».
pub fn project_section(app: &mut UDrawApp, ui: &mut egui::Ui) {
    widgets::section(
        ui,
        "project",
        tr("Настройки проекта"),
        |ui| {
            uare_ui::controls::help(
                ui,
                tr(
                    "Размер холста = размер рабочей области при экспорте. «Экспорт по холсту» выкл. — рабочая область обрезается по рисунку",
                ),
            );
        },
        |ui| project_settings(app, ui),
    );
}

/// Выравнивание выделенного — во всплывающем разделе.
pub fn align_section(app: &mut UDrawApp, ui: &mut egui::Ui) {
    widgets::section(
        ui,
        "align",
        tr("Выравнивание"),
        |ui| {
            uare_ui::controls::help(ui, tr("Один объект выравнивается по холсту"));
        },
        |ui| align(app, ui),
    );
}

/// Есть ли что выравнивать.
pub fn can_align(app: &UDrawApp) -> bool {
    selection_bounds(&app.doc.doc, &app.selection).is_some()
}

/// Правая панель: инструмент, оформление, образцы, кисти.
pub fn properties(app: &mut UDrawApp, ui: &mut egui::Ui) {
    let area = ui.available_rect_before_wrap();
    let shown = egui::ScrollArea::vertical().id_salt("properties").show(ui, |ui| {
        widgets::panel_body(ui, |ui| {
            if app.tools.kind() == ToolKind::Pencil {
                widgets::section(
                    ui,
                    "tool",
                    tr(app.tools.kind().name()),
                    |ui| {
                        uare_ui::controls::help(ui, tr("Сглаживание действует на новые штрихи: линия идёт за пером на «поводке» и не повторяет дрожь руки, больше — плавнее и меньше узлов. «Нажим пера» — сила нажима пера планшета меняет толщину штриха."));
                    },
                    |ui| {
                        widgets::prop_row(ui, tr("Сглаживание"), |ui| {
                            let mut percent = app.settings.smoothing * 100.0;
                            let slider = ui
                                .add(uare_ui::number::Slider::new(&mut percent, 0.0..=100.0).suffix(" %").fixed_decimals(0))
                                ;
                            if slider.changed() {
                                app.settings.smoothing = percent / 100.0;
                            }
                            // В файл настроек — по отпусканию, а не каждый кадр протяжки.
                            if slider.drag_stopped() || (slider.changed() && !slider.dragged()) {
                                let smoothing = app.settings.smoothing;
                                let ctx = ui.ctx().clone();
                                app.update_config(&ctx, |c| c.pencil_smoothing = smoothing);
                            }
                        });
                        widgets::prop_row(ui, tr("Нажим"), |ui| ui.add(uare_ui::controls::Switch::new(&mut app.settings.pressure, "")));
                    },
                );
            }
            let title = if app.selection.is_empty() {
                tr("Оформление").to_owned()
            } else {
                tf("Оформление: выделено {}", &[&app.selection.len()])
            };
            if selection_bounds(&app.doc.doc, &app.selection).is_some() {
                widgets::section(ui, "transform", tr("Трансформация"), |_| {}, |ui| transform(app, ui));
            }

            crate::shape_props::section(app, ui);
            // без выделения оформление нужно только инструментам, что рисуют новые фигуры
            if !app.selection.is_empty() || app.tools.kind().uses_style() {
                widgets::section(
                    ui,
                    "appearance",
                    &title,
                    |ui| {
                        uare_ui::controls::help(ui, tr("Без выделения — оформление новых фигур"));
                    },
                    |ui| appearance(app, ui),
                );
            }
            crate::gradient::section(app, ui);
            crate::pathfinder::section(app, ui);
            // эффекты выбранного слоя — последней карточкой
            crate::effects_ui::section(app, ui);
        });
    });
    // ни одной карточки — только поля `panel_body`
    if shown.content_size.y < 10.0 {
        uare_ui::widgets::placeholder(ui, area, tr("Ничего не выбрано"));
    }
}

/// Обводка и заливка: у выделенных фигур, а без выделения — для новых.
/// Цвет выбирается в диалоге, как в Photoshop; толщина — ползунком.
fn appearance(app: &mut UDrawApp, ui: &mut egui::Ui) {
    let before = appearance::current(app);
    let mut edit = before;
    for target in [ColorTarget::Fill, ColorTarget::Stroke] {
        widgets::prop_row(ui, tr(target.label()), |ui| {
            let (rect, response) = ui.allocate_exact_size(
                Vec2::new(uare_ui::widgets::field_box_w(ui), theme::FIELD_HEIGHT),
                egui::Sense::click(),
            );
            color::paint_swatch(ui.painter(), rect, edit.color(target), 4.0);
            let p = theme::palette(ui.ctx());
            // Текстурную заливку видно по значку: цвет под ним — тот, что вернётся при выборе цвета.
            if target == ColorTarget::Fill && crate::images::first_texture(app).is_some() {
                let mark = egui::Rect::from_center_size(rect.center(), Vec2::splat(16.0));
                ui.painter().rect_filled(mark.expand(2.0), 3.0, p.panel);
                egui::Image::new(icons::TEXTURE).tint(p.text).paint_at(ui, mark);
            }
            let frame = if app.color.target == target { p.accent } else { p.button_stroke };
            ui.painter().rect_stroke(rect, 4.0, egui::Stroke::new(1.0, frame), egui::StrokeKind::Outside);
            if response.on_hover_text(tr("Выбрать цвет…")).clicked() {
                crate::picker::open(app, target);
            }
            // тумблер — в начале второй колонки сетки
            ui.add_space(uare_ui::number::SLOT + 4.0);
            let mut on = edit.color(target).is_some();
            if ui.add(uare_ui::controls::Switch::new(&mut on, "")).on_hover_text(tr("Включить или выключить")).changed()
            {
                edit.set_color(target, on.then(|| edit.raw_color(target)));
            }
        });
    }
    widgets::prop_row(ui, tr("Толщина"), |ui| {
        // Толщина вне диапазона ползунка не подрезается при показе: иначе пустая правка каждый кадр.
        let slider = uare_ui::number::Slider::new(&mut edit.width, 0.5..=100.0).clamping(egui::SliderClamping::Edits);
        ui.add(slider.logarithmic(true).suffix(" px").max_decimals(1));
    });
    widgets::prop_row(ui, tr("Положение"), |ui| {
        let options = [
            (StrokeAlign::Outside, tr("Снаружи")),
            (StrokeAlign::Center, tr("Центр")),
            (StrokeAlign::Inside, tr("Внутри")),
        ];
        ui.add_enabled_ui(edit.stroke && appearance::alignable(app), |ui| {
            uare_ui::controls::segmented_grid(ui, &mut edit.align, &options);
        });
    });
    appearance::apply(app, &before, &edit, EditKind::Gesture);
}

/// Положение, размер и поворот выделения.
fn transform(app: &mut UDrawApp, ui: &mut egui::Ui) {
    let doc = &app.doc.doc;
    let Some(bounds) = selection_bounds(doc, &app.selection) else { return };
    fn field<'a>(v: &'a mut f64, prefix: &str) -> uare_ui::number::Number<'a> {
        uare_ui::number::Number::new(v).prefix(prefix).suffix(" px").max_decimals(1)
    }
    // Команда — только по правке поля пользователем. Сравнение пересобранного
    // прямоугольника с исходным давало ложные «изменения» и пустой шаг истории каждый кадр.
    let (mut x, mut y) = (bounds.x0, bounds.y0);
    let (mut w, mut h) = (bounds.width(), bounds.height());
    let moved = widgets::prop_row(ui, tr("Позиция"), |ui| {
        let x_changed = ui.add(field(&mut x, "X ")).changed();
        ui.add(field(&mut y, "Y ")).changed() || x_changed
    });
    let (w0, h0) = (w, h);
    let mut lock = app.settings.size_lock;
    let mut toggled = false;
    // замок — в конце колонки подписи, как у «Масштаба» в UKeyAnimate
    let resized = uare_ui::widgets::row_tool(
        ui,
        tr("Размер"),
        |ui| {
            let src = if lock { icons::LOCK } else { icons::LOCK_OPEN };
            toggled = uare_ui::widgets::icon_toggle(ui, src, lock, tr("Пропорционально")).clicked();
        },
        |ui| {
            let w_changed = ui.add(field(&mut w, "W ").range(0.1..=100_000.0).clamp_existing_to_range(false)).changed();
            let h_changed = ui.add(field(&mut h, "H ").range(0.1..=100_000.0).clamp_existing_to_range(false)).changed();
            if lock && w0 > 1e-9 && h0 > 1e-9 {
                if w_changed {
                    h = h0 * w / w0;
                } else if h_changed {
                    w = w0 * h / h0;
                }
            }
            w_changed || h_changed
        },
    );
    if toggled {
        lock = !lock;
    }
    app.settings.size_lock = lock;
    // Поле поворота копит угол, пока выделение то же самое.
    let selection = app.selection.clone();
    let mut angle = match &app.rotation_field {
        Some((ids, a)) if *ids == selection => *a,
        _ => 0.0,
    };
    let before_angle = angle;
    let mut quick = None;
    let rotated = widgets::prop_row(ui, tr("Поворот"), |ui| {
        let changed =
            ui.add(uare_ui::number::Number::new(&mut angle).suffix(" °").max_decimals(1).speed(0.5)).changed();
        let buttons: [(egui::ImageSource<'static>, &str, &'static str, Affine); 4] = [
            (icons::ROTATE_CCW, "Повернуть на 90° против часовой", "поворот", Affine::rotate(-FRAC_PI_2)),
            (icons::ROTATE_CW, "Повернуть на 90° по часовой", "поворот", Affine::rotate(FRAC_PI_2)),
            (icons::FLIP_H, "Отразить по горизонтали", "отражение", Affine::FLIP_X),
            (icons::FLIP_V, "Отразить по вертикали", "отражение", Affine::FLIP_Y),
        ];
        // ряд значков ровно во вторую колонку сетки, как в UKeyAnimate
        let items = buttons.clone().map(|(icon, tip, _, _)| (icon, tr(tip)));
        if let Some(i) = uare_ui::controls::icon_row(ui, &items) {
            let (_, _, label, a) = buttons[i].clone();
            quick = Some((label, a));
        }
        changed
    });
    app.rotation_field = Some((selection, angle));

    if let Some((label, a)) = quick {
        app.transform_selection(label, a);
        return;
    }
    let mut commands: Vec<Box<dyn Command>> = Vec::new();
    if moved || resized {
        let edit = ud_model::kurbo::Rect::from_origin_size((x, y), (w, h));
        let label = if resized { "масштаб" } else { "перемещение" };
        commands.extend(transform_about(doc, &app.selection, label, fit_rect(bounds, edit)));
    }
    if rotated && (angle - before_angle).abs() > f64::EPSILON {
        let turn = Affine::rotate((angle - before_angle).to_radians());
        commands.extend(transform_about(doc, &app.selection, "поворот", about(bounds.center().to_vec2(), turn)));
    }
    if !commands.is_empty() {
        app.execute_ui_edit(commands);
    }
}

/// Выравнивание и распределение выделенных объектов (как «Align» в UKeyAnimate).
fn align(app: &mut UDrawApp, ui: &mut egui::Ui) {
    let count = ud_tools::align::units(&app.doc.doc, &app.selection, app.merged_selection).len();
    let mut to = app.settings.align_to;
    // как в UKeyAnimate: подпись, под ней сегменты во всю ширину
    uare_ui::widgets::caption(ui, tr("Относительно"));
    uare_ui::controls::segmented_full(
        ui,
        &mut to,
        &[(AlignTo::Canvas, tr("Холст")), (AlignTo::Selection, tr("Выделение"))],
    );
    ui.add_space(4.0);
    app.settings.align_to = to;
    type Row = (&'static str, [(Align, egui::ImageSource<'static>, &'static str); 4]);
    let rows: [Row; 2] = [
        (
            "По горизонтали",
            [
                (Align::Left, icons::ALIGN_LEFT, "По левому краю"),
                (Align::CenterX, icons::ALIGN_CENTER, "По центру"),
                (Align::Right, icons::ALIGN_RIGHT, "По правому краю"),
                (Align::DistributeX, icons::DISTRIBUTE_X, "Распределить по горизонтали"),
            ],
        ),
        (
            "По вертикали",
            [
                (Align::Top, icons::ALIGN_TOP, "По верхнему краю"),
                (Align::CenterY, icons::ALIGN_MIDDLE, "По середине"),
                (Align::Bottom, icons::ALIGN_BOTTOM, "По нижнему краю"),
                (Align::DistributeY, icons::DISTRIBUTE_Y, "Распределить по вертикали"),
            ],
        ),
    ];
    let mut clicked = None;
    for (label, buttons) in rows {
        widgets::prop_row(ui, tr(label), |ui| {
            // кнопки во всю ширину строки, правый край вровень с сегментами выше
            let items =
                buttons.clone().map(|(op, icon, tip)| (icon, ud_tools::align::applicable(op, to, count), tr(tip)));
            if let Some(i) = uare_ui::controls::icon_cells(ui, &items) {
                clicked = Some(buttons[i].0);
            }
        });
    }
    if let Some(op) = clicked {
        let commands = ud_tools::align::align_commands(&app.doc.doc, &app.selection, app.merged_selection, op, to);
        if !commands.is_empty() {
            app.execute_all(commands, None);
        }
    }
}

/// Команда преобразования выделения матрицей `a` (в координатах документа).
fn transform_about(
    doc: &ud_model::Document,
    ids: &[NodeId],
    label: &'static str,
    a: Affine,
) -> Option<Box<dyn Command>> {
    transform_snapshot(label, &snapshot(doc, ids), a).map(|c| Box::new(c) as Box<dyn Command>)
}

fn project_settings(app: &mut UDrawApp, ui: &mut egui::Ui) {
    let canvas = app.doc.doc.canvas;
    let (mut w, mut h) = app.layers_panel.canvas_edit.unwrap_or((canvas.width, canvas.height));
    widgets::prop_row(ui, tr("Размер"), |ui| {
        ui.add(uare_ui::number::Number::new(&mut w).range(1..=8192).prefix("W ").suffix(" px"));
        ui.add(uare_ui::number::Number::new(&mut h).range(1..=8192).prefix("H ").suffix(" px"));
    });
    app.layers_panel.canvas_edit = Some((w, h));
    let changed = (w, h) != (canvas.width, canvas.height);
    if changed {
        widgets::prop_row(ui, "", |ui| {
            if ui.button(tr("Применить размер")).clicked() {
                app.execute(Box::new(SetCanvas::new(Canvas { width: w, height: h, ..canvas })));
                app.canvas.fit_requested = true;
            }
        });
    }
    widgets::prop_row(ui, tr("Фон"), |ui| {
        // тумблер «фон есть» — в первой колонке, цвет — во второй,
        // недоступен, пока фон выключен
        let mut rgba = canvas.background.unwrap_or(Rgba::WHITE).to_rgba8();
        let mut on = canvas.background.is_some();
        // колонка полей: тумблер в начале первой, образец — с начала второй
        let start = ui.cursor().left();
        let switched = ui.add(uare_ui::controls::Switch::new(&mut on, "")).changed();
        let second = start + uare_ui::widgets::field_w(ui) + ui.spacing().item_spacing.x;
        ui.add_space((second - ui.cursor().left()).max(0.0));
        if switched {
            let background = on.then_some(Rgba::WHITE);
            app.execute(Box::new(SetCanvas::new(Canvas { background, ..canvas })));
        }
        if uare_ui::controls::color_swatch(ui, &mut rgba, on).changed() && on {
            let background = Some(Rgba::from_rgba8(rgba));
            app.execute_ui_edit(vec![Box::new(SetCanvas::new(Canvas { background, ..canvas }))]);
        }
    });
}

pub fn status_bar(app: &mut UDrawApp, ui: &mut egui::Ui) {
    let p = theme::palette(ui.ctx());
    let hint = app
        .tools
        .current_ref()
        .map_or_else(|| tr("Перетаскивайте холст").to_owned(), |t| tr_msg(t.hint()).into_owned());
    // Справа — масштаб и координаты, слева в остатке — сообщение, обрезанное по ширине.
    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
        // масштаб, рендер и координаты — только когда виден холст
        if app.start.is_none() {
            ui.label(RichText::new(format!("{:.0} %", app.canvas.view.zoom * 100.0)).color(p.text_weak));
            ui.label(RichText::new(tr(app.canvas.backend().label())).color(p.text_weak))
                .on_hover_text(tr("Чем рисуется холст"));
            if let Some(pos) = app.canvas.cursor_doc {
                ui.label(RichText::new(format!("X {:.0}  Y {:.0}", pos.x, pos.y)).color(p.text_weak).monospace());
            }
        }
        if !app.status.text.is_empty() && widgets::icon_button(ui, icons::CLOSE, true, tr("Скрыть сообщение")).clicked()
        {
            app.status.text.clear();
        }
        ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
            let (text, color) = if app.status.text.is_empty() && app.start.is_some() {
                (String::new(), p.text_weak)
            } else if app.status.text.is_empty() {
                (hint.clone(), p.text_weak)
            } else {
                let color = if app.status.is_error { ui.visuals().error_fg_color } else { p.text_weak };
                (tr_msg(&app.status.text).into_owned(), color)
            };
            ui.add(egui::Label::new(RichText::new(text).color(color)).truncate()).on_hover_text(hint);
        });
    });
}
