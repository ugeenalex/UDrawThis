use kurbo::{Affine, BezPath, Point};
use ud_model::{AddNode, Command, Geometry, Node, Paint, StrokeSample, Style};
use ud_scene::{DrawOp, stroke_op};

use crate::{PointerEvent, PointerPhase, Tool, ToolCtx};

/// Free Hand Pencil: собирает сэмплы, сглаживает и аппроксимирует кривыми Безье.
#[derive(Debug, Default)]
pub struct PencilTool {
    samples: Vec<StrokeSample>,
    started_at: f64,
}

impl PencilTool {
    /// Минимальное расстояние между сэмплами в пикселях экрана, чтобы не копить дрожание.
    const MIN_STEP_PX: f64 = 1.0;
}

impl Tool for PencilTool {
    fn name(&self) -> &'static str {
        "Карандаш"
    }

    fn on_event(&mut self, event: &PointerEvent, ctx: &ToolCtx<'_>) -> Vec<Box<dyn Command>> {
        let sample = StrokeSample {
            pos: event.pos,
            pressure: event.pressure,
            t: (event.time - self.started_at) as f32,
        };
        match event.phase {
            PointerPhase::Press => {
                self.started_at = event.time;
                self.samples = vec![StrokeSample { t: 0.0, ..sample }];
                Vec::new()
            }
            PointerPhase::Move if !self.samples.is_empty() => {
                let far_enough = self.samples.last().is_none_or(|last| {
                    last.pos.distance(event.pos) * ctx.zoom >= Self::MIN_STEP_PX
                });
                if far_enough {
                    self.samples.push(sample);
                }
                Vec::new()
            }
            PointerPhase::Release if !self.samples.is_empty() => {
                self.samples.push(sample);
                let samples = std::mem::take(&mut self.samples);
                let accuracy = ctx.style.smoothing / ctx.zoom.max(1e-6);
                let Some(fitted) = fit_stroke(&samples, accuracy) else {
                    return Vec::new();
                };
                let style = Style::stroke(ctx.style.stroke, ctx.style.stroke_width);
                let node = Node::shape("Штрих", Geometry::Freehand { samples, fitted }, style);
                vec![Box::new(AddNode::new(ctx.target, usize::MAX, node))]
            }
            _ => Vec::new(),
        }
    }

    fn overlay(&self, ctx: &ToolCtx<'_>) -> Vec<DrawOp> {
        if self.samples.len() < 2 {
            return Vec::new();
        }
        let path = polyline(self.samples.iter().map(|s| s.pos));
        vec![stroke_op(
            &path,
            ctx.style.stroke_width,
            &Paint::Solid(ctx.style.stroke),
            1.0,
            Affine::IDENTITY,
        )]
    }

    fn cancel(&mut self) {
        self.samples.clear();
    }
}

/// Сглаживание скользящим средним (окно 3, концы фиксированы), сплайн Катмулла — Рома
/// через точки и упрощение до минимального числа кривых Безье с заданной точностью.
pub fn fit_stroke(samples: &[StrokeSample], accuracy: f64) -> Option<BezPath> {
    if samples.len() < 2 {
        return None;
    }
    let points: Vec<Point> = samples.iter().map(|s| s.pos).collect();
    let smoothed: Vec<Point> = (0..points.len())
        .map(|i| {
            if i == 0 || i + 1 == points.len() {
                points[i]
            } else {
                let sum = points[i - 1].to_vec2() + points[i].to_vec2() + points[i + 1].to_vec2();
                (sum / 3.0).to_point()
            }
        })
        .collect();
    let spline = catmull_rom(&smoothed);
    Some(kurbo::simplify::simplify_bezpath(
        spline.iter(),
        accuracy,
        &kurbo::simplify::SimplifyOptions::default(),
    ))
}

/// Гладкий G1-сплайн через все точки: упрощение kurbo рассчитано на гладкий вход.
fn catmull_rom(points: &[Point]) -> BezPath {
    let mut path = BezPath::new();
    let Some(&first) = points.first() else {
        return path;
    };
    path.move_to(first);
    let at = |i: isize| points[i.clamp(0, points.len() as isize - 1) as usize];
    for i in 0..points.len().saturating_sub(1) {
        let i = i as isize;
        let (p0, p1, p2, p3) = (at(i - 1), at(i), at(i + 1), at(i + 2));
        let c1 = p1 + (p2 - p0) / 6.0;
        let c2 = p2 - (p3 - p1) / 6.0;
        path.curve_to(c1, c2, p2);
    }
    path
}

fn polyline(points: impl IntoIterator<Item = Point>) -> BezPath {
    let mut path = BezPath::new();
    for (i, p) in points.into_iter().enumerate() {
        if i == 0 {
            path.move_to(p)
        } else {
            path.line_to(p)
        }
    }
    path
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Modifiers, ToolStyle};
    use ud_model::{Document, History};

    fn event(phase: PointerPhase, x: f64, y: f64, time: f64) -> PointerEvent {
        PointerEvent {
            phase,
            pos: Point::new(x, y),
            pressure: 1.0,
            time,
            modifiers: Modifiers::default(),
        }
    }

    #[test]
    fn stroke_is_fitted_with_fewer_segments_than_samples() {
        let mut doc = Document::default();
        let layer = doc.root_layers[0];
        let style = ToolStyle::default();
        let mut tool = PencilTool::default();
        let mut commands = Vec::new();
        {
            let ctx = ToolCtx {
                doc: &doc,
                target: Some(layer),
                style: &style,
                zoom: 1.0,
            };
            tool.on_event(&event(PointerPhase::Press, 0.0, 0.0, 0.0), &ctx);
            for i in 1..200 {
                let x = f64::from(i);
                tool.on_event(
                    &event(PointerPhase::Move, x, (x / 20.0).sin() * 30.0, x / 100.0),
                    &ctx,
                );
            }
            commands.extend(tool.on_event(&event(PointerPhase::Release, 200.0, 0.0, 2.0), &ctx));
        }
        assert_eq!(commands.len(), 1);
        let mut history = History::default();
        history.execute(&mut doc, commands.remove(0));
        let id = doc.children_of(Some(layer))[0];
        let ud_model::NodeKind::Shape {
            geom: Geometry::Freehand { samples, fitted },
            ..
        } = &doc.node(id).unwrap().kind
        else {
            panic!("ожидался штрих");
        };
        assert!(
            fitted.elements().len() < samples.len() / 4,
            "кривая должна быть компактнее сэмплов"
        );
    }
}
