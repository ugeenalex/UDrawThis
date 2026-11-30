use ud_tools::{PenTool, PencilTool, ShapeKind, ShapeTool, Tool};

/// Инструменты на панели. Рука (панорама) не меняет документ и живёт в холсте.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ToolKind {
    Pencil,
    Pen,
    Rectangle,
    Ellipse,
    Triangle,
    Pan,
}

impl ToolKind {
    pub const ALL: [Self; 6] = [Self::Pencil, Self::Pen, Self::Rectangle, Self::Ellipse, Self::Triangle, Self::Pan];

    #[must_use]
    pub const fn icon(self) -> &'static str {
        match self {
            Self::Pencil => "✏",
            Self::Pen => "✒",
            Self::Rectangle => "⬛",
            Self::Ellipse => "⭕",
            Self::Triangle => "🔺",
            Self::Pan => "✋",
        }
    }

    #[must_use]
    pub const fn title(self) -> &'static str {
        match self {
            Self::Pencil => "Карандаш (P)",
            Self::Pen => "Безье (B)",
            Self::Rectangle => "Прямоугольник (M)",
            Self::Ellipse => "Эллипс (L)",
            Self::Triangle => "Треугольник (Y)",
            Self::Pan => "Рука (H, или пробел / средняя кнопка)",
        }
    }
}

#[derive(Debug)]
pub struct ToolBox {
    pencil: PencilTool,
    pen: PenTool,
    rectangle: ShapeTool,
    ellipse: ShapeTool,
    triangle: ShapeTool,
    active: ToolKind,
}

impl Default for ToolBox {
    fn default() -> Self {
        Self {
            pencil: PencilTool::default(),
            pen: PenTool::default(),
            rectangle: ShapeTool::new(ShapeKind::Rectangle),
            ellipse: ShapeTool::new(ShapeKind::Ellipse),
            triangle: ShapeTool::new(ShapeKind::Triangle),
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
        match self.active {
            ToolKind::Pencil => Some(&mut self.pencil),
            ToolKind::Pen => Some(&mut self.pen),
            ToolKind::Rectangle => Some(&mut self.rectangle),
            ToolKind::Ellipse => Some(&mut self.ellipse),
            ToolKind::Triangle => Some(&mut self.triangle),
            ToolKind::Pan => None,
        }
    }

    #[must_use]
    pub fn current_ref(&self) -> Option<&dyn Tool> {
        match self.active {
            ToolKind::Pencil => Some(&self.pencil),
            ToolKind::Pen => Some(&self.pen),
            ToolKind::Rectangle => Some(&self.rectangle),
            ToolKind::Ellipse => Some(&self.ellipse),
            ToolKind::Triangle => Some(&self.triangle),
            ToolKind::Pan => None,
        }
    }
}
