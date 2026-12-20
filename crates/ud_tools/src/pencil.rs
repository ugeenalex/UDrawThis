use crate::{InputEvent, Overlay, PointerEvent, Tool, ToolCtx, ToolOutput, writable_layer};
use kurbo::{BezPath, Point, Vec2};
use ud_geom::{StrokeSmoother, fit_cubics};
use ud_model::command::AddNode;
use ud_model::{BezierPath, Geometry, Node, NodeId, StrokeSample};

/// Free Hand Pencil: сглаживание ввода и фит кривыми Безье.
#[derive(Debug, Default)]
pub struct PencilTool {
    stroke: Option<Stroke>,
}

#[derive(Debug)]
struct Stroke {
    layer: NodeId,
    smoother: StrokeSmoother,
    samples: Vec<StrokeSample>,
    start_time: f64,
    /// Начало прямого отрезка, пока зажат Shift.
    anchor: Option<Point>,
}

impl Stroke {
    fn record(&mut self, ev: &PointerEvent) {
        // Допустимое сужение: время штриха в секундах помещается в f32.
        #[allow(clippy::cast_possible_truncation)]
        let t = (ev.time - self.start_time) as f32;
        // Shift — прямая под 0/45/90° от точки, где его зажали
        let pos = if ev.mods.shift {
            let last = self.samples.last().map_or(ev.pos, |s| s.pos);
            crate::snap::constrain_45(*self.anchor.get_or_insert(last), ev.pos)
        } else {
            self.anchor = None;
            ev.pos
        };
        self.samples.push(StrokeSample { pos, pressure: ev.pressure, t });
        self.smoother.push(pos);
    }
}

impl PencilTool {
    /// Допуск фиттинга растёт со сглаживанием: 0.4…4 экранных пикселя
    /// (больше допуск — меньше узлов и плавнее кривая).
    fn tolerance(ctx: &ToolCtx<'_>) -> f64 {
        ctx.screen_px(0.4 + 3.6 * ctx.smoothing.clamp(0.0, 1.0))
    }

    fn commit(&mut self, last: Point, ctx: &ToolCtx<'_>) -> ToolOutput {
        let Some(mut stroke) = self.stroke.take() else { return ToolOutput::default() };
        stroke.smoother.finish(last);
        let mut points = stroke.smoother.into_points();
        if points.len() < 2 {
            // Клик без движения — точка: короткий отрезок с круглыми концами.
            let p = points.first().copied().unwrap_or(last);
            points = vec![p, p + Vec2::new(ctx.screen_px(0.01), 0.0)];
        }
        let fitted = BezierPath::from_cubics(&fit_cubics(&points, Self::tolerance(ctx)));
        if fitted.is_empty() {
            return ToolOutput::default();
        }
        #[allow(clippy::cast_possible_truncation)]
        let geometry = Geometry::Freehand { samples: stroke.samples, smoothing: ctx.smoothing as f32, fitted };
        let style = crate::new_shape_style(ctx, &geometry);
        let node = Node::shape("Штрих", geometry, style);
        ToolOutput::command(AddNode::new("штрих карандашом", node, Some(stroke.layer), None))
    }
}

impl Tool for PencilTool {
    fn name(&self) -> &'static str {
        "Карандаш"
    }

    fn hint(&self) -> &'static str {
        "Ведите с зажатой кнопкой, Shift — прямая под 45°/90°. Сглаживание — в панели «Свойства». Alt над контуром — добавить точку, над узлом — удалить."
    }

    fn on_event(&mut self, ev: &InputEvent, ctx: &ToolCtx<'_>) -> ToolOutput {
        match ev {
            InputEvent::Down(p) => match writable_layer(ctx.doc, ctx.layer) {
                Ok(layer) => {
                    let mut stroke = Stroke {
                        layer,
                        smoother: StrokeSmoother::new(ctx.smoothing, ctx.screen_px(1.0)),
                        samples: Vec::new(),
                        start_time: p.time,
                        anchor: None,
                    };
                    stroke.record(p);
                    self.stroke = Some(stroke);
                    ToolOutput::default()
                }
                Err(msg) => ToolOutput::status(msg),
            },
            InputEvent::Move { ev: p, pressed: true } => {
                if let Some(stroke) = &mut self.stroke {
                    stroke.record(p);
                }
                ToolOutput::default()
            }
            InputEvent::Up(p) => {
                let Some(stroke) = &mut self.stroke else { return ToolOutput::default() };
                stroke.record(p);
                let last = stroke.samples.last().map_or(p.pos, |s| s.pos);
                self.commit(last, ctx)
            }
            InputEvent::Key(crate::ToolKey::Escape) => {
                self.cancel();
                ToolOutput::default()
            }
            InputEvent::Move { pressed: false, .. } | InputEvent::Key(_) => ToolOutput::default(),
        }
    }

    fn overlay(&self, ctx: &ToolCtx<'_>) -> Overlay {
        let Some(stroke) = &self.stroke else { return Overlay::default() };
        let mut path = BezPath::new();
        let mut points = stroke.smoother.points().iter();
        if let Some(&first) = points.next() {
            path.move_to(first);
            points.for_each(|&p| path.line_to(p));
            // Сглаженная линия идёт чуть позади пера: хвост до сырой точки,
            // чтобы превью не отставало от курсора.
            if let Some(raw) = stroke.samples.last() {
                path.line_to(raw.pos);
            }
        }
        Overlay {
            preview: Some((path, ctx.style.clone())),
            preview_samples: stroke.samples.clone(),
            ..Overlay::default()
        }
    }

    fn finish(&mut self, ctx: &ToolCtx<'_>) -> ToolOutput {
        let last = self.stroke.as_ref().and_then(|s| s.samples.last()).map(|s| s.pos);
        last.map_or_else(ToolOutput::default, |p| self.commit(p, ctx))
    }

    fn cancel(&mut self) {
        self.stroke = None;
    }

    fn is_active(&self) -> bool {
        self.stroke.is_some()
    }
}
