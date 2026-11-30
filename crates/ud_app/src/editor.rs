use ud_model::{AddNode, Command, Document, History, Node, NodeId, RemoveNode, SetVisible};
use ud_tools::{PencilTool, ShapeKind, ShapeTool, Tool, ToolCtx, ToolStyle};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToolKind {
    Pencil,
    Rectangle,
    Ellipse,
    Triangle,
}

impl ToolKind {
    pub const ALL: [Self; 4] = [Self::Pencil, Self::Rectangle, Self::Ellipse, Self::Triangle];

    pub fn label(self) -> &'static str {
        match self {
            Self::Pencil => "Карандаш (B)",
            Self::Rectangle => "Прямоугольник (M)",
            Self::Ellipse => "Эллипс (L)",
            Self::Triangle => "Треугольник (Y)",
        }
    }

    fn create(self) -> Box<dyn Tool> {
        match self {
            Self::Pencil => Box::new(PencilTool::default()),
            Self::Rectangle => Box::new(ShapeTool::new(ShapeKind::Rectangle)),
            Self::Ellipse => Box::new(ShapeTool::new(ShapeKind::Ellipse)),
            Self::Triangle => Box::new(ShapeTool::new(ShapeKind::Triangle)),
        }
    }
}

/// Состояние редактора, общее для всех панелей.
pub struct Editor {
    pub doc: Document,
    pub history: History,
    pub style: ToolStyle,
    tool_kind: ToolKind,
    tool: Box<dyn Tool>,
    active_layer: NodeId,
}

impl Default for Editor {
    fn default() -> Self {
        let doc = Document::default();
        let active_layer = doc.root_layers[0];
        Self {
            doc,
            history: History::default(),
            style: ToolStyle::default(),
            tool_kind: ToolKind::Pencil,
            tool: ToolKind::Pencil.create(),
            active_layer,
        }
    }
}

impl Editor {
    pub fn tool_kind(&self) -> ToolKind {
        self.tool_kind
    }

    pub fn set_tool(&mut self, kind: ToolKind) {
        if kind != self.tool_kind {
            self.tool.cancel();
            self.tool_kind = kind;
            self.tool = kind.create();
        }
    }

    pub fn active_layer(&self) -> NodeId {
        self.active_layer
    }

    pub fn set_active_layer(&mut self, id: NodeId) {
        if self.doc.root_layers.contains(&id) {
            self.active_layer = id;
        }
    }

    /// Пропускает событие через инструмент и применяет полученные команды.
    pub fn handle_pointer(&mut self, event: &ud_tools::PointerEvent, zoom: f64) {
        let ctx = ToolCtx {
            doc: &self.doc,
            target: Some(self.active_layer),
            style: &self.style,
            zoom,
        };
        log::debug!("{:?} {:?}", event.phase, event.pos);
        let commands = self.tool.on_event(event, &ctx);
        for command in commands {
            self.execute(command);
        }
    }

    pub fn overlay(&self, zoom: f64) -> Vec<ud_scene::DrawOp> {
        let ctx = ToolCtx {
            doc: &self.doc,
            target: Some(self.active_layer),
            style: &self.style,
            zoom,
        };
        self.tool.overlay(&ctx)
    }

    pub fn cancel_gesture(&mut self) {
        self.tool.cancel();
    }

    pub fn execute(&mut self, command: Box<dyn Command>) {
        self.history.execute(&mut self.doc, command);
        self.ensure_active_layer();
    }

    pub fn undo(&mut self) {
        self.tool.cancel();
        self.history.undo(&mut self.doc);
        self.ensure_active_layer();
    }

    pub fn redo(&mut self) {
        self.tool.cancel();
        self.history.redo(&mut self.doc);
        self.ensure_active_layer();
    }

    pub fn add_layer(&mut self) {
        let name = format!("Слой {}", self.doc.root_layers.len() + 1);
        let index = self
            .doc
            .root_layers
            .iter()
            .position(|&id| id == self.active_layer)
            .map_or(usize::MAX, |i| i + 1);
        self.execute(Box::new(AddNode::new(None, index, Node::layer(name))));
        let placed = index.min(self.doc.root_layers.len() - 1);
        self.active_layer = self.doc.root_layers[placed];
    }

    pub fn remove_active_layer(&mut self) {
        if self.doc.root_layers.len() > 1 {
            self.execute(Box::new(RemoveNode::new(self.active_layer)));
        }
    }

    pub fn set_visible(&mut self, id: NodeId, visible: bool) {
        self.execute(Box::new(SetVisible::new(id, visible)));
    }

    pub fn new_document(&mut self) {
        *self = Self {
            style: self.style,
            ..Self::default()
        };
    }

    fn ensure_active_layer(&mut self) {
        if !self.doc.root_layers.contains(&self.active_layer)
            && let Some(&top) = self.doc.root_layers.last()
        {
            self.active_layer = top;
        }
    }
}
