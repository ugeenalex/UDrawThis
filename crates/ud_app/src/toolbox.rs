use crate::icons;
use eframe::egui;
use ud_tools::{
    BSplineTool, FillTool, GradientTool, NodeTool, PenTool, PencilTool, QuickNodes, SelectTool, ShapeKind, ShapeTool,
    Tool,
};

/// Инструменты на панели. Рука (панорама) не меняет документ и живёт в холсте.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ToolKind {
    Select,
    Nodes,
    Pencil,
    Pen,
    BSpline,
    Rectangle,
    Ellipse,
    Triangle,
    Fill,
    Gradient,
    Pan,
}

impl ToolKind {
    /// Берёт заливку и обводку из «Оформления»: без выделения оно задаёт вид новых фигур.
    #[must_use]
    pub const fn uses_style(self) -> bool {
        !matches!(self, Self::Select | Self::Nodes | Self::Gradient | Self::Pan)
    }

    pub const ALL: [Self; 11] = [
        Self::Select,
        Self::Nodes,
        Self::Pencil,
        Self::Pen,
        Self::BSpline,
        Self::Rectangle,
        Self::Ellipse,
        Self::Triangle,
        Self::Fill,
        Self::Gradient,
        Self::Pan,
    ];

    #[must_use]
    pub const fn icon(self) -> egui::ImageSource<'static> {
        match self {
            Self::Select => icons::SELECT,
            Self::Nodes => icons::NODES,
            Self::Pencil => icons::PENCIL,
            Self::Pen => icons::PEN,
            Self::BSpline => icons::BSPLINE,
            Self::Rectangle => icons::RECTANGLE,
            Self::Ellipse => icons::ELLIPSE,
            Self::Triangle => icons::TRIANGLE,
            Self::Fill => icons::FILL,
            Self::Gradient => icons::GRADIENT,
            Self::Pan => icons::PAN,
        }
    }

    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Select => "Выбор",
            Self::Nodes => "Редактор точек",
            Self::Pencil => "Карандаш",
            Self::Pen => "Безье",
            Self::BSpline => "B-spline",
            Self::Rectangle => "Прямоугольник",
            Self::Ellipse => "Эллипс",
            Self::Triangle => "Треугольник",
            Self::Fill => "Заливка",
            Self::Gradient => "Градиент",
            Self::Pan => "Рука",
        }
    }

    /// Подсказка кнопки: «Карандаш (P)».
    #[must_use]
    pub fn tooltip(self) -> String {
        let key = format!("{:?}", self.key());
        match self {
            Self::Pan => {
                crate::i18n::tf("{} ({}, или пробел / средняя кнопка)", &[&crate::i18n::tr(self.name()), &key])
            }
            _ => format!("{} ({key})", crate::i18n::tr(self.name())),
        }
    }

    /// Системный курсор над холстом.
    #[must_use]
    pub const fn cursor(self) -> egui::CursorIcon {
        match self {
            Self::Select | Self::Nodes | Self::Gradient => egui::CursorIcon::Default,
            Self::Fill => egui::CursorIcon::Cell,
            Self::Pan => egui::CursorIcon::Grab,
            _ => egui::CursorIcon::Crosshair,
        }
    }

    /// Значок инструмента у курсора: видно, чем сейчас рисуешь.
    #[must_use]
    pub const fn badge(self) -> Option<egui::ImageSource<'static>> {
        match self {
            Self::Select | Self::Pan => None,
            _ => Some(self.icon()),
        }
    }

    /// Горячая клавиша без модификаторов.
    #[must_use]
    pub const fn key(self) -> egui::Key {
        match self {
            Self::Select => egui::Key::V,
            Self::Nodes => egui::Key::A,
            Self::Pencil => egui::Key::P,
            Self::Pen => egui::Key::B,
            Self::BSpline => egui::Key::S,
            Self::Rectangle => egui::Key::M,
            Self::Ellipse => egui::Key::L,
            Self::Triangle => egui::Key::Y,
            Self::Fill => egui::Key::K,
            Self::Gradient => egui::Key::G,
            Self::Pan => egui::Key::H,
        }
    }
}

#[derive(Debug)]
pub struct ToolBox {
    select: SelectTool,
    nodes: NodeTool,
    // Инструменты рисования обёрнуты в QuickNodes: Alt над контуром добавляет и удаляет точки.
    pencil: QuickNodes<PencilTool>,
    pen: QuickNodes<PenTool>,
    bspline: QuickNodes<BSplineTool>,
    rectangle: QuickNodes<ShapeTool>,
    ellipse: QuickNodes<ShapeTool>,
    triangle: QuickNodes<ShapeTool>,
    fill: FillTool,
    gradient: GradientTool,
    active: ToolKind,
}

impl Default for ToolBox {
    fn default() -> Self {
        Self {
            select: SelectTool::default(),
            nodes: NodeTool::default(),
            pencil: QuickNodes::new(PencilTool::default()),
            pen: QuickNodes::new(PenTool::default()),
            bspline: QuickNodes::new(BSplineTool::default()),
            rectangle: QuickNodes::new(ShapeTool::new(ShapeKind::Rectangle)),
            ellipse: QuickNodes::new(ShapeTool::new(ShapeKind::Ellipse)),
            triangle: QuickNodes::new(ShapeTool::new(ShapeKind::Triangle)),
            fill: FillTool,
            gradient: GradientTool::default(),
            active: ToolKind::Pencil,
        }
    }
}

impl ToolBox {
    #[must_use]
    pub const fn kind(&self) -> ToolKind {
        self.active
    }

    pub fn set_kind(&mut self, kind: ToolKind) {
        self.active = kind;
    }

    /// Активный инструмент рисования (`None` для руки).
    pub fn current(&mut self) -> Option<&mut dyn Tool> {
        Some(match self.active {
            ToolKind::Select => &mut self.select,
            ToolKind::Nodes => &mut self.nodes,
            ToolKind::Pencil => &mut self.pencil,
            ToolKind::Pen => &mut self.pen,
            ToolKind::BSpline => &mut self.bspline,
            ToolKind::Rectangle => &mut self.rectangle,
            ToolKind::Ellipse => &mut self.ellipse,
            ToolKind::Triangle => &mut self.triangle,
            ToolKind::Fill => &mut self.fill,
            ToolKind::Gradient => &mut self.gradient,
            ToolKind::Pan => return None,
        })
    }

    #[must_use]
    pub fn current_ref(&self) -> Option<&dyn Tool> {
        Some(match self.active {
            ToolKind::Select => &self.select,
            ToolKind::Nodes => &self.nodes,
            ToolKind::Pencil => &self.pencil,
            ToolKind::Pen => &self.pen,
            ToolKind::BSpline => &self.bspline,
            ToolKind::Rectangle => &self.rectangle,
            ToolKind::Ellipse => &self.ellipse,
            ToolKind::Triangle => &self.triangle,
            ToolKind::Fill => &self.fill,
            ToolKind::Gradient => &self.gradient,
            ToolKind::Pan => return None,
        })
    }

    /// Инструмент «Градиент»: панель читает и задаёт его выбранную опорную точку.
    pub const fn gradient_mut(&mut self) -> &mut GradientTool {
        &mut self.gradient
    }

    #[must_use]
    pub const fn gradient(&self) -> &GradientTool {
        &self.gradient
    }
}
