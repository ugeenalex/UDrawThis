//! Выравнивание и распределение объектов между собой и относительно холста.

use crate::hit::geometry_bounds;
use kurbo::{Rect, Vec2};
use ud_model::command::TranslateNodes;
use ud_model::{Command, Document, NodeId};

/// Что делает кнопка панели «Выравнивание».
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Align {
    Left,
    CenterX,
    Right,
    /// Равные промежутки по горизонтали.
    DistributeX,
    Top,
    CenterY,
    Bottom,
    /// Равные промежутки по вертикали.
    DistributeY,
}

impl Align {
    #[must_use]
    pub const fn is_distribute(self) -> bool {
        matches!(self, Self::DistributeX | Self::DistributeY)
    }
}

/// Относительно чего выравнивать.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum AlignTo {
    /// Общая рамка выделенных объектов.
    #[default]
    Selection,
    /// Рабочая область (холст).
    Canvas,
}

/// Объекты, которые двигаются как одно целое: каждый выделенный объект,
/// а выделение слоя или папки (`merged`) — всё вместе.
#[must_use]
pub fn units(doc: &Document, selection: &[NodeId], merged: bool) -> Vec<(Vec<NodeId>, Rect)> {
    let editable: Vec<NodeId> = selection.iter().copied().filter(|&id| doc.is_editable(id)).collect();
    let groups: Vec<Vec<NodeId>> =
        if merged { vec![editable] } else { editable.into_iter().map(|id| vec![id]).collect() };
    groups
        .into_iter()
        .filter_map(|ids| {
            let bounds = ids.iter().filter_map(|&id| geometry_bounds(doc, id)).reduce(|a, b| a.union(b))?;
            Some((ids, bounds))
        })
        .collect()
}

/// Можно ли выполнить действие для стольких объектов.
#[must_use]
pub const fn applicable(op: Align, to: AlignTo, count: usize) -> bool {
    match (op.is_distribute(), to) {
        (false, _) => count >= 1,
        // По холсту распределяются и два объекта: крайние встают к краям.
        (true, AlignTo::Canvas) => count >= 2,
        (true, AlignTo::Selection) => count >= 3,
    }
}

/// Сдвиг каждой рамки. Один объект относительно выделения выравнивается по холсту.
#[must_use]
pub fn offsets(rects: &[Rect], canvas: Rect, op: Align, to: AlignTo) -> Vec<Vec2> {
    let union = rects.iter().copied().reduce(|a, b| a.union(b));
    let reference = match (to, union) {
        (AlignTo::Selection, Some(u)) if rects.len() > 1 => u,
        _ => canvas,
    };
    let along = |r: &Rect, x: bool| if x { (r.x0, r.x1) } else { (r.y0, r.y1) };
    let delta = |d: f64, x: bool| if x { Vec2::new(d, 0.0) } else { Vec2::new(0.0, d) };
    match op {
        Align::Left => rects.iter().map(|r| delta(reference.x0 - r.x0, true)).collect(),
        Align::Right => rects.iter().map(|r| delta(reference.x1 - r.x1, true)).collect(),
        Align::CenterX => rects.iter().map(|r| delta(reference.center().x - r.center().x, true)).collect(),
        Align::Top => rects.iter().map(|r| delta(reference.y0 - r.y0, false)).collect(),
        Align::Bottom => rects.iter().map(|r| delta(reference.y1 - r.y1, false)).collect(),
        Align::CenterY => rects.iter().map(|r| delta(reference.center().y - r.center().y, false)).collect(),
        Align::DistributeX | Align::DistributeY => {
            let x = op == Align::DistributeX;
            let mut out = vec![Vec2::ZERO; rects.len()];
            if rects.len() < 2 {
                return out;
            }
            let (start, end) = along(&reference, x);
            let sizes: f64 = rects.iter().map(|r| along(r, x).1 - along(r, x).0).sum();
            #[allow(clippy::cast_precision_loss)]
            let gap = (end - start - sizes) / (rects.len() - 1) as f64;
            let mut order: Vec<usize> = (0..rects.len()).collect();
            order.sort_by(|&a, &b| along(&rects[a], x).0.total_cmp(&along(&rects[b], x).0));
            let mut cursor = start;
            for i in order {
                let (lo, hi) = along(&rects[i], x);
                out[i] = delta(cursor - lo, x);
                cursor += hi - lo + gap;
            }
            out
        }
    }
}

/// Команды выравнивания выделения; пусто, если двигать нечего.
#[must_use]
pub fn align_commands(
    doc: &Document,
    selection: &[NodeId],
    merged: bool,
    op: Align,
    to: AlignTo,
) -> Vec<Box<dyn Command>> {
    let units = units(doc, selection, merged);
    if !applicable(op, to, units.len()) {
        return Vec::new();
    }
    let canvas = Rect::new(0.0, 0.0, f64::from(doc.canvas.width), f64::from(doc.canvas.height));
    let rects: Vec<Rect> = units.iter().map(|(_, r)| *r).collect();
    units
        .into_iter()
        .zip(offsets(&rects, canvas, op, to))
        .filter(|(_, d)| d.hypot2() > 1e-18)
        .map(|((ids, _), d)| Box::new(TranslateNodes::new(ids, d)) as Box<dyn Command>)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const CANVAS: Rect = Rect::new(0.0, 0.0, 100.0, 100.0);

    #[test]
    fn single_object_aligns_to_canvas() {
        let r = [Rect::new(10.0, 10.0, 30.0, 20.0)];
        assert_eq!(offsets(&r, CANVAS, Align::Right, AlignTo::Selection), vec![Vec2::new(70.0, 0.0)]);
        assert_eq!(offsets(&r, CANVAS, Align::CenterY, AlignTo::Canvas), vec![Vec2::new(0.0, 35.0)]);
    }

    #[test]
    fn objects_align_to_selection_bounds() {
        let r = [Rect::new(10.0, 0.0, 20.0, 10.0), Rect::new(40.0, 50.0, 60.0, 60.0)];
        assert_eq!(offsets(&r, CANVAS, Align::Left, AlignTo::Selection), vec![Vec2::ZERO, Vec2::new(-30.0, 0.0)]);
        assert_eq!(offsets(&r, CANVAS, Align::Bottom, AlignTo::Selection), vec![Vec2::new(0.0, 50.0), Vec2::ZERO]);
    }

    #[test]
    fn distribute_makes_equal_gaps() {
        let r = [Rect::new(0.0, 0.0, 10.0, 10.0), Rect::new(60.0, 0.0, 70.0, 10.0), Rect::new(20.0, 0.0, 40.0, 10.0)];
        let off = offsets(&r, CANVAS, Align::DistributeX, AlignTo::Selection);
        // Ширина 70, объекты 40 → два промежутка по 15: 0–10, 25–45, 60–70.
        assert_eq!(off, vec![Vec2::ZERO, Vec2::ZERO, Vec2::new(5.0, 0.0)]);
        let off = offsets(&r[..2], CANVAS, Align::DistributeX, AlignTo::Canvas);
        assert_eq!(off, vec![Vec2::ZERO, Vec2::new(30.0, 0.0)]);
    }
}
