use ud_tools::{PenTool, PencilTool, Tool};

/// Инструменты на панели. Рука (панорама) не меняет документ и живёт в холсте.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ToolKind {
    Pencil,
    Pen,
    Pan,
}

impl ToolKind {
    pub const ALL: [Self; 3] = [Self::Pencil, Self::Pen, Self::Pan];

    #[must_use]
    pub const fn icon(self) -> &'static str {
        match self {
            Self::Pencil => "✏",
            Self::Pen => "✒",
            Self::Pan => "✋",
        }
    }

    #[must_use]
    pub const fn title(self) -> &'static str {
        match self {
            Self::Pencil => "Карандаш (P)",
            Self::Pen => "Безье (B)",
            Self::Pan => "Рука (H, или пробел / средняя кнопка)",
        }
    }
}

#[derive(Debug, Default)]
pub struct ToolBox {
    pencil: PencilTool,
    pen: PenTool,
    active: Option<ToolKind>,
}

impl ToolBox {
    #[must_use]
    pub fn kind(&self) -> ToolKind {
        self.active.unwrap_or(ToolKind::Pencil)
    }

    pub fn set_kind(&mut self, kind: ToolKind) {
        self.active = Some(kind);
    }

    /// Активный инструмент рисования (`None` для руки).
    pub fn current(&mut self) -> Option<&mut dyn Tool> {
        match self.kind() {
            ToolKind::Pencil => Some(&mut self.pencil),
            ToolKind::Pen => Some(&mut self.pen),
            ToolKind::Pan => None,
        }
    }

    #[must_use]
    pub fn current_ref(&self) -> Option<&dyn Tool> {
        match self.kind() {
            ToolKind::Pencil => Some(&self.pencil),
            ToolKind::Pen => Some(&self.pen),
            ToolKind::Pan => None,
        }
    }
}
