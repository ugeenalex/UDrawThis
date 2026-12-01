//! Правка узлов с Alt поверх инструментов рисования, как перо в Illustrator:
//! Alt над пустым местом контура — добавить точку, Alt над узлом — удалить её.
//!
//! [`QuickNodes`] — обёртка над любым инструментом: пока инструмент ничего не
//! строит и зажат Alt, события над контурами перехватываются, остальные
//! передаются инструменту без изменений.

use crate::hit::{distance_sq_to_path, shapes_top_down};
use crate::path_edit::{self, node_points};
use crate::select::HIT_TOLERANCE_PX;
use crate::{InputEvent, Overlay, OverlayHandle, PointerEvent, Tool, ToolCtx, ToolCursor, ToolOutput};
use kurbo::Point;
use ud_model::command::SetGeometry;
use ud_model::{Geometry, NodeId};

/// Радиус захвата узла, экранные пиксели.
const NODE_RADIUS_PX: f64 = 6.0;

/// Что сделает щелчок с Alt.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum QuickAction {
    Add,
    Remove(usize),
}

/// Контур под курсором и действие над ним.
#[derive(Clone, Debug)]
struct QuickHit {
    id: NodeId,
    geometry: Geometry,
    action: QuickAction,
}

#[derive(Debug, Default)]
pub struct QuickNodes<T> {
    inner: T,
    hover: Option<QuickHit>,
    /// Нажатие ушло на правку узла: перетаскивание и отпускание инструменту не нужны.
    swallow: bool,
}

impl<T: Tool> QuickNodes<T> {
    #[must_use]
    pub const fn new(inner: T) -> Self {
        Self { inner, hover: None, swallow: false }
    }

    /// Перехват возможен, только пока инструмент ничего не строит.
    fn armed(&self, p: &PointerEvent) -> bool {
        p.mods.alt && !self.inner.is_active()
    }

    fn apply(&mut self, hit: QuickHit, ctx: &ToolCtx<'_>, pos: Point) -> ToolOutput {
        let result = match hit.action {
            QuickAction::Add => Ok(path_edit::insert_node(hit.geometry, pos).0),
            QuickAction::Remove(i) => path_edit::remove_nodes(&hit.geometry, &[i]),
        };
        let mut out = match result {
            Ok(geometry) => ToolOutput::command(SetGeometry::new(hit.id, geometry)),
            Err(err) => ToolOutput::status(err.message()),
        };
        // Правленая фигура выделяется, чтобы были видны её узлы.
        if !ctx.selection.contains(&hit.id) {
            out.select = Some(vec![hit.id]);
        }
        self.hover = probe(ctx, pos);
        out
    }
}

/// Контур под курсором: сначала выделенные фигуры, затем любые сверху вниз.
fn probe(ctx: &ToolCtx<'_>, pos: Point) -> Option<QuickHit> {
    let doc = ctx.doc;
    let node_radius = ctx.screen_px(NODE_RADIUS_PX);
    let line_tol = ctx.screen_px(HIT_TOLERANCE_PX);
    let candidates = ctx.selection.iter().copied().chain(shapes_top_down(doc));
    candidates.filter(|&id| doc.is_editable(id)).find_map(|id| {
        let geometry = doc.shape(id)?.0.to_editable();
        if matches!(geometry, Geometry::Compound(_)) {
            return None;
        }
        let action = match node_points(&geometry).iter().rposition(|p| p.distance(pos) <= node_radius) {
            Some(i) => QuickAction::Remove(i),
            None if distance_sq_to_path(&geometry.to_bezpath(), pos) <= line_tol * line_tol => QuickAction::Add,
            None => return None,
        };
        Some(QuickHit { id, geometry, action })
    })
}

impl<T: Tool> Tool for QuickNodes<T> {
    fn name(&self) -> &'static str {
        self.inner.name()
    }

    fn hint(&self) -> &'static str {
        self.inner.hint()
    }

    fn on_event(&mut self, ev: &InputEvent, ctx: &ToolCtx<'_>) -> ToolOutput {
        match ev {
            InputEvent::Move { ev: p, pressed: false } => {
                self.hover = if self.armed(p) { probe(ctx, p.pos) } else { None };
            }
            InputEvent::Down(p) if self.armed(p) => {
                if let Some(hit) = probe(ctx, p.pos) {
                    self.swallow = true;
                    return self.apply(hit, ctx, p.pos);
                }
            }
            InputEvent::Move { pressed: true, .. } if self.swallow => return ToolOutput::default(),
            InputEvent::Up(_) if self.swallow => {
                self.swallow = false;
                return ToolOutput::default();
            }
            _ => {}
        }
        self.inner.on_event(ev, ctx)
    }

    fn overlay(&self, ctx: &ToolCtx<'_>) -> Overlay {
        let mut overlay = self.inner.overlay(ctx);
        let Some(hit) = &self.hover else { return overlay };
        overlay.outlines.push(hit.geometry.to_bezpath());
        let highlighted = |i: usize| hit.action == QuickAction::Remove(i);
        let bspline = matches!(hit.geometry, Geometry::BSpline(_));
        overlay.handles.extend(node_points(&hit.geometry).into_iter().enumerate().map(|(i, pos)| {
            if bspline {
                OverlayHandle::Control { pos, highlighted: highlighted(i) }
            } else {
                OverlayHandle::Node { pos, highlighted: highlighted(i) }
            }
        }));
        overlay
    }

    fn finish(&mut self, ctx: &ToolCtx<'_>) -> ToolOutput {
        self.hover = None;
        self.inner.finish(ctx)
    }

    fn cancel(&mut self) {
        self.hover = None;
        self.swallow = false;
        self.inner.cancel();
    }

    fn is_active(&self) -> bool {
        self.swallow || self.inner.is_active()
    }

    fn cursor(&self) -> Option<ToolCursor> {
        match self.hover.as_ref().map(|h| h.action) {
            Some(QuickAction::Add) => Some(ToolCursor::AddNode),
            Some(QuickAction::Remove(_)) => Some(ToolCursor::RemoveNode),
            None => self.inner.cursor(),
        }
    }

    fn wants_keys(&self) -> bool {
        self.inner.wants_keys()
    }

    fn snaps(&self) -> bool {
        self.inner.snaps()
    }
}
