use crate::{Command, CommandError, Document};

/// История правок с отметкой «сохранено» для индикатора несохранённых изменений.
#[derive(Debug)]
pub struct History {
    undo: Vec<Box<dyn Command>>,
    redo: Vec<Box<dyn Command>>,
    limit: usize,
    /// Глубина стека undo в момент сохранения; `None` — сохранённое состояние недостижимо.
    saved_depth: Option<usize>,
}

impl Default for History {
    fn default() -> Self {
        Self::new(500)
    }
}

impl History {
    #[must_use]
    pub const fn new(limit: usize) -> Self {
        Self { undo: Vec::new(), redo: Vec::new(), limit, saved_depth: Some(0) }
    }

    /// Применяет команду и кладёт её в историю. Ошибка не меняет историю.
    pub fn execute(&mut self, doc: &mut Document, mut cmd: Box<dyn Command>) -> Result<(), CommandError> {
        cmd.apply(doc)?;
        if self.saved_depth.is_some_and(|d| d > self.undo.len()) {
            self.saved_depth = None;
        }
        self.redo.clear();
        self.undo.push(cmd);
        if self.undo.len() > self.limit {
            self.undo.remove(0);
            self.saved_depth = self.saved_depth.and_then(|d| d.checked_sub(1));
        }
        Ok(())
    }

    pub fn undo(&mut self, doc: &mut Document) -> Result<bool, CommandError> {
        let Some(mut cmd) = self.undo.pop() else { return Ok(false) };
        if let Err(err) = cmd.revert(doc) {
            self.undo.push(cmd);
            return Err(err);
        }
        self.redo.push(cmd);
        Ok(true)
    }

    pub fn redo(&mut self, doc: &mut Document) -> Result<bool, CommandError> {
        let Some(mut cmd) = self.redo.pop() else { return Ok(false) };
        if let Err(err) = cmd.apply(doc) {
            self.redo.push(cmd);
            return Err(err);
        }
        self.undo.push(cmd);
        Ok(true)
    }

    #[must_use]
    pub fn undo_label(&self) -> Option<&str> {
        self.undo.last().map(|c| c.label())
    }

    #[must_use]
    pub fn redo_label(&self) -> Option<&str> {
        self.redo.last().map(|c| c.label())
    }

    pub fn mark_saved(&mut self) {
        self.saved_depth = Some(self.undo.len());
    }

    #[must_use]
    pub fn is_dirty(&self) -> bool {
        self.saved_depth != Some(self.undo.len())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::command::{AddNode, RemoveNode, SetNodeProps};
    use crate::Node;

    #[test]
    fn undo_redo_add_keeps_same_id() {
        let mut doc = Document::default();
        let mut history = History::default();
        let layer = doc.layers()[0];
        history
            .execute(&mut doc, Box::new(AddNode::new("слой", Node::layer("A"), None, None)))
            .unwrap();
        let added = *doc.layers().last().unwrap();
        assert_ne!(added, layer);

        assert!(history.undo(&mut doc).unwrap());
        assert_eq!(doc.layers(), &[layer]);
        assert!(history.redo(&mut doc).unwrap());
        assert_eq!(doc.layers(), &[layer, added]);
        doc.validate().unwrap();
    }

    #[test]
    fn remove_and_undo_restores_order() {
        let mut doc = Document::default();
        let mut history = History::default();
        history.execute(&mut doc, Box::new(AddNode::new("", Node::layer("B"), None, None))).unwrap();
        let order = doc.layers().to_vec();
        history.execute(&mut doc, Box::new(RemoveNode::new(order[0]))).unwrap();
        assert_eq!(doc.layers(), &order[1..]);
        history.undo(&mut doc).unwrap();
        assert_eq!(doc.layers(), order.as_slice());
    }

    #[test]
    fn props_swap_roundtrip() {
        let mut doc = Document::default();
        let mut history = History::default();
        let id = doc.layers()[0];
        let mut props = doc.node(id).unwrap().props();
        props.name = "Фон".into();
        props.opacity = 0.5;
        history.execute(&mut doc, Box::new(SetNodeProps::new(id, props))).unwrap();
        assert_eq!(doc.node(id).unwrap().name, "Фон");
        history.undo(&mut doc).unwrap();
        assert_eq!(doc.node(id).unwrap().name, "Слой 1");
        assert!((doc.node(id).unwrap().opacity - 1.0).abs() < f32::EPSILON);
    }

    #[test]
    fn dirty_tracking() {
        let mut doc = Document::default();
        let mut history = History::default();
        assert!(!history.is_dirty());
        history.execute(&mut doc, Box::new(AddNode::new("", Node::layer("B"), None, None))).unwrap();
        assert!(history.is_dirty());
        history.mark_saved();
        assert!(!history.is_dirty());
        history.undo(&mut doc).unwrap();
        assert!(history.is_dirty());
        history.redo(&mut doc).unwrap();
        assert!(!history.is_dirty());
        history.undo(&mut doc).unwrap();
        history.execute(&mut doc, Box::new(AddNode::new("", Node::layer("C"), None, None))).unwrap();
        assert!(history.is_dirty());
    }
}
