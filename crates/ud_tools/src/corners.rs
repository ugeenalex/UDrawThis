//! Контрольные точки скругления углов у живого примитива (как Live Corners в Illustrator).
//!
//! Точка стоит на биссектрисе угла: на постоянном экранном отступе от вершины
//! плюс расстояние до центра дуги. Протяжка вдоль биссектрисы меняет радиус.
//! «Выбор» показывает точки всех углов и скругляет их разом, «Редактор точек» —
//! точку выбранной вершины и скругляет только её.

use crate::{OverlayHandle, ToolCtx};
use kurbo::{Point, Shape};
use ud_model::command::SetGeometry;
use ud_model::{CornerInfo, Geometry, NodeId, Primitive};

/// Отступ точки от вершины при нулевом радиусе, экранные пиксели.
const OFFSET_PX: f64 = 14.0;
/// Радиус захвата точки, экранные пиксели.
const GRAB_PX: f64 = 6.0;
/// Фигура меньше этого на экране — у «Выбора» точек нет, чтобы не мешать переносу.
const MIN_SHAPE_PX: f64 = 4.0 * OFFSET_PX;

/// Какие углы показывает и правит инструмент.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Corners {
    /// Все углы, протяжка любой точки скругляет их разом.
    All,
    /// Только угол с этим номером.
    One(usize),
}

impl Corners {
    const fn shows(self, i: usize) -> bool {
        match self {
            Self::All => true,
            Self::One(k) => k == i,
        }
    }
}

/// Редактируемая фигура-примитив с углами.
pub(crate) fn live_primitive<'a>(ctx: &ToolCtx<'a>, id: NodeId) -> Option<&'a Primitive> {
    let Some((Geometry::Primitive(prim), _)) = ctx.doc.shape(id) else { return None };
    (prim.corner_count() > 0 && ctx.doc.is_editable(id)).then_some(prim)
}

/// Единственная выделенная фигура-примитив, достаточно крупная для точек на ней («Выбор»).
pub(crate) fn selected_target<'a>(ctx: &ToolCtx<'a>) -> Option<(NodeId, &'a Primitive)> {
    let &[id] = ctx.selection else { return None };
    let prim = live_primitive(ctx, id)?;
    let bounds = prim.to_bezpath().bounding_box();
    (bounds.width().min(bounds.height()) * ctx.zoom >= MIN_SHAPE_PX).then_some((id, prim))
}

/// Положение точки угла и её расстояние от вершины.
fn widget(c: &CornerInfo, ctx: &ToolCtx<'_>) -> (Point, f64) {
    let distance = ctx.screen_px(OFFSET_PX) + c.effective / c.sin_half;
    (c.vertex + c.bisector * distance, distance)
}

/// Маркеры точек для оверлея.
pub(crate) fn handles(prim: &Primitive, which: Corners, ctx: &ToolCtx<'_>) -> Vec<OverlayHandle> {
    let selected = matches!(which, Corners::One(_));
    prim.corners()
        .iter()
        .enumerate()
        .filter(|(i, _)| which.shows(*i))
        .map(|(_, c)| OverlayHandle::Corner { pos: widget(c, ctx).0, selected })
        .collect()
}

/// Захват точки угла под указателем.
pub(crate) fn grab(id: NodeId, prim: &Primitive, which: Corners, pos: Point, ctx: &ToolCtx<'_>) -> Option<CornerGrab> {
    let radius = ctx.screen_px(GRAB_PX);
    prim.corners().iter().enumerate().filter(|(i, _)| which.shows(*i)).find_map(|(index, c)| {
        let (at, distance) = widget(c, ctx);
        (pos.distance(at) <= radius).then(|| CornerGrab {
            id,
            index,
            only: matches!(which, Corners::One(_)),
            original: prim.clone(),
            slack: (pos - c.vertex).dot(c.bisector) - distance,
        })
    })
}

/// Перетаскивание точки скругления.
#[derive(Clone, Debug)]
pub(crate) struct CornerGrab {
    id: NodeId,
    index: usize,
    /// Правится только этот угол, иначе все.
    only: bool,
    /// Примитив до начала протяжки: радиус считается от него.
    original: Primitive,
    /// Сдвиг указателя от точки вдоль биссектрисы в момент захвата.
    slack: f64,
}

impl CornerGrab {
    /// Команда нового радиуса по положению указателя.
    pub fn drag(&self, pos: Point, ctx: &ToolCtx<'_>) -> Option<SetGeometry> {
        let c = *self.original.corners().get(self.index)?;
        let along = (pos - c.vertex).dot(c.bisector) - self.slack - ctx.screen_px(OFFSET_PX);
        let target = self.only.then_some(self.index);
        let radius = (along * c.sin_half).clamp(0.0, self.original.max_corner_radius(target));
        let mut prim = self.original.clone();
        prim.set_corner_radius(target, radius);
        Some(SetGeometry::labeled(self.id, Geometry::Primitive(prim), "скругление"))
    }
}
