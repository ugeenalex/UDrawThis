use crate::{Command, CommandError, Document};

/// Ключ жеста: команды с одинаковым ключом подряд складываются в один шаг отмены.
pub type GroupKey = u64;

/// Шаг истории: одна или несколько команд, отменяемых вместе.
#[derive(Debug)]
struct Entry {
    commands: Vec<Box<dyn Command>>,
    group: Option<GroupKey>,
}

impl Entry {
    fn label(&self) -> &str {
        self.commands.first().map_or("", |c| c.label())
    }

    fn apply(&mut self, doc: &mut Document) -> Result<(), CommandError> {
        apply_all(&mut self.commands, doc)
    }

    fn revert(&mut self, doc: &mut Document) -> Result<(), CommandError> {
        for (i, cmd) in self.commands.iter_mut().enumerate().rev() {
            if let Err(err) = cmd.revert(doc) {
                // Возвращаем уже отменённые обратно, чтобы шаг остался целым.
                for done in &mut self.commands[i + 1..] {
                    let _ = done.apply(doc);
                }
                return Err(err);
            }
        }
        Ok(())
    }

    /// Добавить уже применённые команды, давая последней поглотить их.
    fn extend(&mut self, commands: Vec<Box<dyn Command>>) {
        for cmd in commands {
            let absorbed = self.commands.last_mut().is_some_and(|last| last.absorb(cmd.as_ref()));
            if !absorbed {
                self.commands.push(cmd);
            }
        }
    }
}

/// Применяет команды по порядку; при ошибке откатывает применённые.
fn apply_all(commands: &mut [Box<dyn Command>], doc: &mut Document) -> Result<(), CommandError> {
    for i in 0..commands.len() {
        if let Err(err) = commands[i].apply(doc) {
            for done in commands[..i].iter_mut().rev() {
                let _ = done.revert(doc);
            }
            return Err(err);
        }
    }
    Ok(())
}

/// История правок с отметкой «сохранено» для индикатора несохранённых изменений.
#[derive(Debug)]
pub struct History {
    undo: Vec<Entry>,
    redo: Vec<Entry>,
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
    pub fn execute(&mut self, doc: &mut Document, cmd: Box<dyn Command>) -> Result<(), CommandError> {
        self.execute_all(doc, vec![cmd], None)
    }

    /// Применяет команды одним шагом. Если `group` совпадает с ключом последнего
    /// шага, команды дописываются к нему (непрерывный жест вроде перетаскивания).
    pub fn execute_all(
        &mut self,
        doc: &mut Document,
        mut commands: Vec<Box<dyn Command>>,
        group: Option<GroupKey>,
    ) -> Result<(), CommandError> {
        if commands.is_empty() {
            return Ok(());
        }
        apply_all(&mut commands, doc)?;
        self.redo.clear();
        let depth = self.undo.len();
        if let Some(last) = self.undo.last_mut().filter(|e| group.is_some() && e.group == group) {
            if self.saved_depth == Some(depth) {
                self.saved_depth = None;
            }
            last.extend(commands);
            return Ok(());
        }
        if self.saved_depth.is_some_and(|d| d > depth) {
            self.saved_depth = None;
        }
        self.undo.push(Entry { commands, group });
        if self.undo.len() > self.limit {
            self.undo.remove(0);
            self.saved_depth = self.saved_depth.and_then(|d| d.checked_sub(1));
        }
        Ok(())
    }

    /// Закрыть текущий жест: следующая команда с тем же ключом начнёт новый шаг.
    pub fn seal(&mut self) {
        if let Some(last) = self.undo.last_mut() {
            last.group = None;
        }
    }

    pub fn undo(&mut self, doc: &mut Document) -> Result<bool, CommandError> {
        let Some(mut entry) = self.undo.pop() else {
            return Ok(false);
        };
        if let Err(err) = entry.revert(doc) {
            self.undo.push(entry);
            return Err(err);
        }
        entry.group = None;
        self.redo.push(entry);
        Ok(true)
    }

    pub fn redo(&mut self, doc: &mut Document) -> Result<bool, CommandError> {
        let Some(mut entry) = self.redo.pop() else {
            return Ok(false);
        };
        entry.apply(doc)?;
        self.undo.push(entry);
        Ok(true)
    }

    #[must_use]
    pub fn undo_label(&self) -> Option<&str> {
        self.undo.last().map(Entry::label)
    }

    #[must_use]
    pub fn redo_label(&self) -> Option<&str> {
        self.redo.last().map(Entry::label)
    }

    pub fn mark_saved(&mut self) {
        self.seal();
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
    use crate::Node;
    use crate::command::{AddNode, RemoveNode, SetNodeProps};

    #[test]
    fn undo_redo_add_keeps_same_id() {
        let mut doc = Document::default();
        let mut history = History::default();
        let layer = doc.layers()[0];
        history.execute(&mut doc, Box::new(AddNode::new("слой", Node::layer("A"), None, None))).unwrap();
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

    #[test]
    fn grouped_drag_is_one_undo_step() {
        use crate::command::TranslateNodes;
        use crate::{Geometry, Primitive, Style};
        use kurbo::{Rect, Vec2};
        let mut doc = Document::default();
        let mut history = History::default();
        let layer = doc.layers()[0];
        let rect = Geometry::Primitive(Primitive::Rect { rect: Rect::new(0.0, 0.0, 10.0, 10.0), radius: 0.0 });
        history
            .execute(
                &mut doc,
                Box::new(AddNode::new("", Node::shape("r", rect.clone(), Style::default()), Some(layer), None)),
            )
            .unwrap();
        let id = doc.shapes_in(layer)[0];
        for _ in 0..10 {
            let cmd: Box<dyn Command> = Box::new(TranslateNodes::new(vec![id], Vec2::new(1.0, 2.0)));
            history.execute_all(&mut doc, vec![cmd], Some(7)).unwrap();
        }
        history.seal();
        let Some((Geometry::Primitive(Primitive::Rect { rect: moved, .. }), _)) = doc.shape(id) else { panic!() };
        assert_eq!(moved.origin(), kurbo::Point::new(10.0, 20.0));
        assert_eq!(history.undo.last().unwrap().commands.len(), 1);
        history.undo(&mut doc).unwrap();
        assert_eq!(doc.shape(id).unwrap().0, &rect);
        history.redo(&mut doc).unwrap();
        history.undo(&mut doc).unwrap();
        assert_eq!(doc.shape(id).unwrap().0, &rect);
    }
}
