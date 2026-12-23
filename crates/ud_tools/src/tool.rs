use crate::InputEvent;
use kurbo::{BezPath, Point, Rect, Vec2};
use std::sync::atomic::{AtomicU64, Ordering};
use ud_model::{Command, Document, GroupKey, NodeId, Style};

/// Контекст, который приложение передаёт инструменту на каждое событие.
#[derive(Clone, Debug)]
pub struct ToolCtx<'a> {
    pub doc: &'a Document,
    /// Активный слой, куда добавляются фигуры.
    pub layer: Option<NodeId>,
    /// Стиль новых фигур.
    pub style: Style,
    /// Масштаб вида: экранных пикселей на единицу документа.
    pub zoom: f64,
    /// Сглаживание карандаша 0..=1.
    pub smoothing: f64,
    /// Выделенные объекты: фигуры и группы (порядок выделения).
    pub selection: &'a [NodeId],
    /// Группа, в которую вошли двойным щелчком: работа только с её объектами.
    pub isolation: Option<NodeId>,
    /// Выделение пришло из панели «Слои» (слой, папка): одна общая рамка
    /// вместо рамки у каждого объекта.
    pub merged: bool,
    /// Замок у «Размера»: ручки рамки сохраняют пропорции (Shift — наоборот).
    pub keep_proportions: bool,
    /// Параметры новых примитивов (число углов, сведение, скругление).
    pub shape: ShapeParams,
    /// Вершина фигуры-примитива, выбранная «Редактором точек» для скругления.
    pub corner: Option<(NodeId, usize)>,
    /// Привязка к направляющим, холсту и объектам (`None` — выключена).
    pub snap: Option<&'a crate::Snapper>,
}

/// Параметры новых прямоугольников и многоугольников из панели свойств.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ShapeParams {
    /// Число углов многоугольника (инструмент «Треугольник»).
    pub sides: u8,
    /// Сведение к центру: больше нуля — звезда.
    pub pinch: f64,
    /// Радиус скругления углов.
    pub corner: f64,
}

impl Default for ShapeParams {
    fn default() -> Self {
        Self { sides: 3, pinch: 0.0, corner: 0.0 }
    }
}

impl ToolCtx<'_> {
    /// Фигуры выделения: группы раскрыты.
    #[must_use]
    pub fn selected_shapes(&self) -> Vec<NodeId> {
        self.doc.expand_shapes(self.selection)
    }

    /// Объект, которым выделяется фигура под курсором (внешняя группа или сама фигура).
    #[must_use]
    pub fn object_of(&self, shape: NodeId) -> NodeId {
        self.doc.object_of(shape, self.isolation)
    }

    /// Перевод экранных пикселей в единицы документа.
    #[must_use]
    pub fn screen_px(&self, px: f64) -> f64 {
        px / self.zoom.max(1e-6)
    }

    /// Привязка, если она включена и не отключена клавишей Ctrl на время жеста.
    #[must_use]
    pub fn snapper(&self, mods: crate::Modifiers) -> Option<&crate::Snapper> {
        self.snap.filter(|_| !mods.ctrl)
    }
}

/// Результат обработки события.
#[derive(Debug, Default)]
pub struct ToolOutput {
    pub commands: Vec<Box<dyn Command>>,
    /// Сообщение для строки состояния.
    pub status: Option<String>,
    /// Новое выделение (`None` — не менять).
    pub select: Option<Vec<NodeId>>,
    /// Ключ жеста: команды одного перетаскивания — один шаг отмены.
    pub group: Option<GroupKey>,
    /// Продублировать выделение на месте (Alt+перетаскивание) в жесте с этим ключом
    /// и выделить копии; следующие команды инструмента двигают уже копии.
    pub duplicate: Option<GroupKey>,
    /// Выделить узлы, которые команды создадут в этом родителе (новая фигура
    /// сразу выделена и правится панелью, какой бы инструмент ни был выбран).
    pub select_created: Option<NodeId>,
    /// Выбрать вершину фигуры для скругления (`Some(None)` — снять выбор, `None` — не менять).
    pub corner: Option<Option<(NodeId, usize)>>,
}

impl ToolOutput {
    #[must_use]
    pub fn command(cmd: impl Command + 'static) -> Self {
        Self { commands: vec![Box::new(cmd)], ..Self::default() }
    }

    #[must_use]
    pub fn status(text: impl Into<String>) -> Self {
        Self { status: Some(text.into()), ..Self::default() }
    }

    #[must_use]
    pub fn select(ids: Vec<NodeId>) -> Self {
        Self { select: Some(ids), ..Self::default() }
    }

    #[must_use]
    pub fn grouped(mut self, group: GroupKey) -> Self {
        self.group = Some(group);
        self
    }
}

/// Новый ключ жеста, уникальный в пределах процесса.
#[must_use]
pub fn next_group() -> GroupKey {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    NEXT.fetch_add(1, Ordering::Relaxed)
}

/// Маркер узла или ручки в оверлее.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum OverlayHandle {
    Node {
        pos: Point,
        highlighted: bool,
    },
    /// Контрольная точка B-сплайна (не лежит на кривой).
    Control {
        pos: Point,
        highlighted: bool,
    },
    Handle {
        anchor: Point,
        pos: Point,
    },
    /// Ручка рамки трансформации; `angle` — поворот рамки, градусы.
    Transform {
        pos: Point,
        angle: f64,
    },
    /// Контрольная точка скругления угла; `selected` — правится только этот угол («Редактор точек»).
    Corner {
        pos: Point,
        selected: bool,
    },
}

/// Курсор, который инструмент просит показать над холстом (поверх курсора инструмента).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ToolCursor {
    Move,
    ResizeHorizontal,
    ResizeVertical,
    /// Диагональ: левый верхний и правый нижний углы.
    ResizeNwSe,
    /// Диагональ: правый верхний и левый нижний углы.
    ResizeNeSw,
    Rotate,
    /// За стороной рамки: наклон.
    Skew,
    /// Alt над контуром: щелчок добавит точку.
    AddNode,
    /// Alt над узлом: щелчок удалит его.
    RemoveNode,
    /// Ручка градиента: перетащить.
    GradientHandle,
    /// Контрольная точка скругления угла.
    CornerHandle,
}

/// Временная графика поверх холста, в координатах документа.
#[derive(Clone, Debug, Default)]
pub struct Overlay {
    /// Превью будущей фигуры в её стиле.
    pub preview: Option<(BezPath, Style)>,
    /// Отсчёты пера для превью: по их нажиму меняется толщина линии превью.
    pub preview_samples: Vec<ud_model::StrokeSample>,
    /// Тонкие вспомогательные линии (резинка до курсора).
    pub guides: Vec<BezPath>,
    pub handles: Vec<OverlayHandle>,
    /// Контуры выделенных фигур (подсветка цветом выделения).
    pub outlines: Vec<BezPath>,
    /// Рамки выделения: четыре угла по кругу.
    pub boxes: Vec<[Point; 4]>,
    /// Рамка выбора протяжкой.
    pub marquee: Option<Rect>,
    /// Ось градиента с опорными точками (инструмент «Градиент»).
    pub gradient: Option<crate::gradient::GradientOverlay>,
    /// Линии и точки, к которым сейчас привязались.
    pub snaps: Vec<crate::SnapLine>,
}

pub trait Tool {
    fn name(&self) -> &'static str;
    /// Подсказка в строке состояния.
    fn hint(&self) -> &'static str;
    fn on_event(&mut self, ev: &InputEvent, ctx: &ToolCtx<'_>) -> ToolOutput;
    fn overlay(&self, ctx: &ToolCtx<'_>) -> Overlay;
    /// Завершить незаконченное построение (смена инструмента, сохранение).
    fn finish(&mut self, ctx: &ToolCtx<'_>) -> ToolOutput;
    /// Сбросить построение без результата.
    fn cancel(&mut self);
    /// Идёт ли построение: отмена (Ctrl+Z) сначала сбрасывает его.
    fn is_active(&self) -> bool;
    /// Курсор под указателем (ручка рамки, фигура); `None` — курсор инструмента.
    fn cursor(&self) -> Option<ToolCursor> {
        None
    }
    /// Нужны ли инструменту Enter/Escape/Delete/Backspace.
    fn wants_keys(&self) -> bool {
        self.is_active()
    }
    /// Привязывать ли указатель к направляющим: да у построения новых узлов и рамок,
    /// нет у выбора и правки (попадание по настоящему положению) и у карандаша.
    fn snaps(&self) -> bool {
        false
    }
    /// Сдвиг стрелками на `delta`: инструмент двигает своё (выбранные узлы);
    /// `None` — приложение двигает выделенные объекты.
    fn nudge(&mut self, _delta: Vec2, _ctx: &ToolCtx<'_>) -> Option<ToolOutput> {
        None
    }
}
