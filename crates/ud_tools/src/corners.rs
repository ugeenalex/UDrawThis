//! Контрольные точки скругления углов у живого примитива (как Live Corners в Illustrator).
//!
//! Точка стоит на биссектрисе угла: на постоянном экранном отступе от вершины
//! плюс расстояние до центра дуги. Протяжка вдоль биссектрисы меняет радиус.

use crate::{OverlayHandle, ToolCtx};
use kurbo::{Point, Shape};
use ud_model::command::SetGeometry;
use ud_model::{CornerInfo, Geometry, NodeId, Primitive};

/// Отступ точки от вершины при нулевом радиусе, экранные пиксели.
const OFFSET_PX: f64 = 14.0;
/// Радиус захвата точки, экранные пиксели.
const GRAB_PX: f64 = 6.0;
/// Фигура меньше этого на экране — точки не показываются, чтобы не мешать переносу.
const MIN_SHAPE_PX: f64 = 4.0 * OFFSET_PX;

/// Единственная выделенная редактируемая фигура-примитив с углами.
pub(crate) fn target<'a>(ctx: &ToolCtx<'a>) -> Option<(NodeId, &'a Primitive)> {
    let &[id] = ctx.selection else { return None };
    let Some((Geometry::Primitive(prim), _)) = ctx.doc.shape(id) else { return None };
    let bounds = prim.to_bezpath().bounding_box();
    let visible = bounds.width().min(bounds.height()) * ctx.zoom >= MIN_SHAPE_PX;
    (prim.corner_count() > 0 && visible && ctx.doc.is_editable(id)).then_some((id, prim))
}

fn offset(ctx: &ToolCtx<'_>) -> f64 {
    ctx.screen_px(OFFSET_PX)
}

/// Расстояние точки от вершины вдоль биссектрисы.
fn widget_distance(c: &CornerInfo, offset: f64) -> f64 {
    offset + c.effective / c.sin_half
}

/// Маркеры точек для оверлея.
pub(crate) fn handles(ctx: &ToolCtx<'_>) -> Vec<OverlayHandle> {
    let Some((_, prim)) = target(ctx) else { return Vec::new() };
    let offset = offset(ctx);
    prim.corners()
        .iter()
        .enumerate()
        .map(|(i, c)| OverlayHandle::Corner {
            pos: c.vertex + c.bisector * widget_distance(c, offset),
            selected: ctx.corner == Some(i),
        })
        .collect()
}

/// Захват точки угла под указателем: фигура, номер угла и сдвиг указателя от точки.
pub(crate) fn grab(pos: Point, ctx: &ToolCtx<'_>) -> Option<CornerGrab> {
    let (id, prim) = target(ctx)?;
    let offset = offset(ctx);
    let radius = ctx.screen_px(GRAB_PX);
    prim.corners().iter().enumerate().find_map(|(index, c)| {
        let distance = widget_distance(c, offset);
        (pos.distance(c.vertex + c.bisector * distance) <= radius).then(|| CornerGrab {
            id,
            index,
            original: prim.clone(),
            slack: (pos - c.vertex).dot(c.bisector) - distance,
        })
    })
}

/// Перетаскивание точки скругления.
#[derive(Clone, Debug)]
pub(crate) struct CornerGrab {
    pub id: NodeId,
    pub index: usize,
    /// Примитив до начала протяжки: радиус считается от него.
    original: Primitive,
    /// Сдвиг указателя от точки вдоль биссектрисы в момент захвата.
    slack: f64,
}

impl CornerGrab {
    /// Команда нового радиуса по положению указателя: всем углам или только этому (`only`).
    pub fn drag(&self, pos: Point, only: bool, ctx: &ToolCtx<'_>) -> Option<SetGeometry> {
        let c = *self.original.corners().get(self.index)?;
        let along = (pos - c.vertex).dot(c.bisector) - self.slack - offset(ctx);
        let target = only.then_some(self.index);
        let radius = (along * c.sin_half).clamp(0.0, self.original.max_corner_radius(target));
        let mut prim = self.original.clone();
        prim.set_corner_radius(target, radius);
        Some(SetGeometry::labeled(self.id, Geometry::Primitive(prim), "скругление"))
    }
}
