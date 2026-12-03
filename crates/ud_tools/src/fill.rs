use crate::hit::shape_at_interior;
use crate::select::HIT_TOLERANCE_PX;
use crate::{InputEvent, Overlay, Tool, ToolCtx, ToolOutput};
use ud_model::FillRule;
use ud_model::command::SetStyle;

/// Заливка: клик по фигуре задаёт ей текущую заливку,
/// Shift+клик — цвет обводки, Alt+клик убирает заливку.
#[derive(Debug, Default)]
pub struct FillTool;

impl FillTool {
    fn apply(ctx: &ToolCtx<'_>, ev: &crate::PointerEvent) -> ToolOutput {
        let Some(id) = shape_at_interior(ctx.doc, ctx.isolation, ev.pos, ctx.screen_px(HIT_TOLERANCE_PX)) else {
            return ToolOutput::status("Под курсором нет фигуры");
        };
        let Some((_, current)) = ctx.doc.shape(id) else { return ToolOutput::default() };
        let bounds = ctx.doc.shape(id).map_or(kurbo::Rect::ZERO, |(g, _)| kurbo::Shape::bounding_box(&g.to_bezpath()));
        let mut style = current.clone();
        if ev.mods.alt {
            style.fill = None;
        } else if ev.mods.shift {
            let Some(paint) = ctx.style.stroke.as_ref().map(|s| s.paint.clone().fitted(bounds)) else {
                return ToolOutput::status("Включите обводку в настройках инструмента");
            };
            let Some(stroke) = &mut style.stroke else {
                return ToolOutput::status("У фигуры нет обводки");
            };
            stroke.paint = paint;
        } else {
            let Some(fill) = ctx.style.fill.clone().map(|p| p.fitted(bounds)) else {
                return ToolOutput::status("Включите заливку в настройках инструмента");
            };
            style.fill = Some(fill);
            // Самопересекающийся штрих заливается целиком, без «дыр».
            style.fill_rule = FillRule::NonZero;
        }
        if style == *current {
            return ToolOutput::default();
        }
        let mut out = ToolOutput::command(SetStyle::new(id, style));
        out.select = Some(vec![id]);
        out
    }
}

impl Tool for FillTool {
    fn name(&self) -> &'static str {
        "Заливка"
    }

    fn hint(&self) -> &'static str {
        "Клик по фигуре — залить текущим цветом, Shift+клик — перекрасить обводку, Alt+клик — убрать заливку."
    }

    fn on_event(&mut self, ev: &InputEvent, ctx: &ToolCtx<'_>) -> ToolOutput {
        match ev {
            InputEvent::Down(p) => Self::apply(ctx, p),
            _ => ToolOutput::default(),
        }
    }

    fn overlay(&self, _ctx: &ToolCtx<'_>) -> Overlay {
        Overlay::default()
    }

    fn finish(&mut self, _ctx: &ToolCtx<'_>) -> ToolOutput {
        ToolOutput::default()
    }

    fn cancel(&mut self) {}

    fn is_active(&self) -> bool {
        false
    }
}
