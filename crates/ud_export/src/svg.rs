//! Экспорт в SVG: та же сцена, что у растрового экспорта (`DrawOp`), записанная векторами.
//!
//! Заливки — контурами (обводки уже переведены в контуры кистью, поэтому выглядят так же,
//! как на холсте), градиенты — `linearGradient` / `radialGradient`, картинки и текстуры —
//! встроенным PNG. Прозрачность и режим наложения слоёв — у групп `<g>`. Попиксельные эффекты
//! слоёв: размытие и тень — фильтрами SVG, остальные (тон, яркость, шум) не переносятся —
//! о них предупреждение.

use std::fmt::Write as _;

use kurbo::{Affine, BezPath, PathEl, Rect};
use ud_model::{BlendMode, EffectKind, FillRule, Rgba};
use ud_scene::{DrawOp, OpPaint};

/// SVG-документ сцены `ops`: `view` — видимая область в координатах документа,
/// `size` — размер в пикселях (атрибуты `width` / `height`). Второе значение —
/// были ли эффекты слоёв, которых в SVG нет.
#[must_use]
pub fn document(ops: &[DrawOp], view: Rect, size: [u32; 2]) -> (String, bool) {
    let mut w = Writer::default();
    for op in ops {
        w.op(op);
    }
    while !w.open.is_empty() {
        w.pop();
    }
    let mut out = String::new();
    let _ = write!(
        out,
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<svg xmlns=\"http://www.w3.org/2000/svg\" xmlns:xlink=\"http://www.w3.org/1999/xlink\" width=\"{}\" height=\"{}\" viewBox=\"{} {} {} {}\">\n",
        size[0],
        size[1],
        num(view.x0),
        num(view.y0),
        num(view.width()),
        num(view.height())
    );
    if !w.defs.is_empty() {
        out.push_str("<defs>\n");
        out.push_str(&w.defs);
        out.push_str("</defs>\n");
    }
    out.push_str(&w.body);
    out.push_str("</svg>\n");
    (out, w.effects)
}

#[derive(Default)]
struct Writer {
    defs: String,
    body: String,
    next_id: usize,
    /// Открытые слои и маски.
    open: Vec<Open>,
    effects: bool,
}

/// Открытый слой: с какого места тела начинается его содержимое; у маски — тело слоя под ней.
enum Open {
    Layer { start: usize },
    Mask { below: String },
}

impl Writer {
    fn id(&mut self, prefix: &str) -> String {
        self.next_id += 1;
        format!("{prefix}{}", self.next_id)
    }

    fn op(&mut self, op: &DrawOp) {
        match op {
            DrawOp::PushLayer { blend, opacity, effects } => {
                // размытие и тень — фильтрами SVG, остальные эффекты не переносятся
                let mut filter = String::new();
                for e in effects.iter().filter(|e| e.is_active()) {
                    match e.kind.clamped() {
                        EffectKind::Blur { radius } => {
                            let _ =
                                write!(filter, "<feGaussianBlur stdDeviation=\"{}\"/>", num(f64::from(radius) / 2.0));
                        }
                        EffectKind::Shadow { color: shadow, opacity, angle, distance, blur } => {
                            let a = f64::from(angle).to_radians();
                            let d = f64::from(distance);
                            let (c, alpha) = color(shadow);
                            let _ = write!(
                                filter,
                                "<feDropShadow dx=\"{}\" dy=\"{}\" stdDeviation=\"{}\" flood-color=\"{c}\" flood-opacity=\"{}\"/>",
                                num(a.cos() * d),
                                num(a.sin() * d),
                                num(f64::from(blur) / 2.0),
                                num(alpha * f64::from(opacity) / 100.0)
                            );
                        }
                        _ => self.effects = true,
                    }
                }
                let filter_attr = if filter.is_empty() {
                    String::new()
                } else {
                    let id = self.id("f");
                    let _ = writeln!(
                        self.defs,
                        "<filter id=\"{id}\" x=\"-50%\" y=\"-50%\" width=\"200%\" height=\"200%\" color-interpolation-filters=\"sRGB\">{filter}</filter>"
                    );
                    format!(" filter=\"url(#{id})\"")
                };
                let mut style = String::new();
                if let Some(mode) = blend_css(*blend) {
                    let _ = write!(style, "mix-blend-mode:{mode};");
                }
                let _ = write!(self.body, "<g{filter_attr}");
                if *opacity < 1.0 {
                    let _ = write!(self.body, " opacity=\"{}\"", num(f64::from(*opacity)));
                }
                if !style.is_empty() {
                    let _ = write!(self.body, " style=\"{style}\"");
                }
                self.body.push_str(">\n");
                self.open.push(Open::Layer { start: self.body.len() });
            }
            DrawOp::PushMask => self.open.push(Open::Mask { below: std::mem::take(&mut self.body) }),
            DrawOp::PopLayer => self.pop(),
            DrawOp::Fill { path, rule, paint } => self.fill(path, *rule, paint),
        }
    }

    fn pop(&mut self) {
        match self.open.pop() {
            Some(Open::Layer { .. }) => self.body.push_str("</g>\n"),
            Some(Open::Mask { below }) => {
                // содержимое слоя заворачивается в группу с маской
                let shape = std::mem::replace(&mut self.body, below);
                let id = self.id("m");
                let _ = writeln!(
                    self.defs,
                    "<mask id=\"{id}\" maskUnits=\"userSpaceOnUse\" x=\"-100000\" y=\"-100000\" width=\"200000\" height=\"200000\">\n{shape}</mask>"
                );
                let start = match self.open.last() {
                    Some(Open::Layer { start }) => *start,
                    _ => 0,
                };
                self.body.insert_str(start, &format!("<g mask=\"url(#{id})\">\n"));
                self.body.push_str("</g>\n");
            }
            None => {}
        }
    }

    /// Цвет заливки. Маска в SVG работает по яркости, а в программе — по прозрачности: фигуры
    /// маски пишутся белыми.
    fn color(&self, c: Rgba) -> (String, f64) {
        if self.in_mask() { ("#ffffff".to_owned(), color(c).1) } else { color(c) }
    }

    /// Фильтр, который делает картинку в маске белой, не трогая прозрачность.
    fn whiten(&mut self) -> String {
        let id = self.id("w");
        let _ = writeln!(
            self.defs,
            "<filter id=\"{id}\" color-interpolation-filters=\"sRGB\"><feColorMatrix values=\"0 0 0 0 1 0 0 0 0 1 0 0 0 0 1 0 0 0 1 0\"/></filter>"
        );
        format!(" filter=\"url(#{id})\"")
    }

    fn in_mask(&self) -> bool {
        self.open.iter().any(|o| matches!(o, Open::Mask { .. }))
    }

    fn fill(&mut self, path: &BezPath, rule: FillRule, paint: &OpPaint) {
        let d = path_data(path);
        if d.is_empty() {
            return;
        }
        let rule = if rule == FillRule::EvenOdd { " fill-rule=\"evenodd\"" } else { "" };
        match paint {
            OpPaint::Solid(c) => {
                let (fill, alpha) = self.color(*c);
                let opacity = if alpha < 1.0 { format!(" fill-opacity=\"{}\"", num(alpha)) } else { String::new() };
                let _ = writeln!(self.body, "<path d=\"{d}\" fill=\"{fill}\"{opacity}{rule}/>");
            }
            OpPaint::Gradient { radial, start, end, stops } => {
                let id = self.id("g");
                let stops: String = stops
                    .iter()
                    .map(|s| {
                        let (c, a) = self.color(s.color);
                        format!(
                            "<stop offset=\"{}\" stop-color=\"{c}\" stop-opacity=\"{}\"/>",
                            num(f64::from(s.offset)),
                            num(a)
                        )
                    })
                    .collect();
                if *radial {
                    let r = start.distance(*end);
                    let _ = writeln!(
                        self.defs,
                        "<radialGradient id=\"{id}\" gradientUnits=\"userSpaceOnUse\" cx=\"{}\" cy=\"{}\" r=\"{}\">{stops}</radialGradient>",
                        num(start.x),
                        num(start.y),
                        num(r)
                    );
                } else {
                    let _ = writeln!(
                        self.defs,
                        "<linearGradient id=\"{id}\" gradientUnits=\"userSpaceOnUse\" x1=\"{}\" y1=\"{}\" x2=\"{}\" y2=\"{}\">{stops}</linearGradient>",
                        num(start.x),
                        num(start.y),
                        num(end.x),
                        num(end.y)
                    );
                }
                let _ = writeln!(self.body, "<path d=\"{d}\" fill=\"url(#{id})\"{rule}/>");
            }
            OpPaint::Image { pixels, transform, opacity, repeat, .. } => {
                let Some(png) = png_data(pixels) else { return };
                let (w, h) = (pixels.width(), pixels.height());
                let href = format!("data:image/png;base64,{}", base64(&png));
                let white = if self.in_mask() { self.whiten() } else { String::new() };
                let opacity =
                    if *opacity < 1.0 { format!(" opacity=\"{}\"", num(f64::from(*opacity))) } else { String::new() };
                if *repeat {
                    // текстура — узор по плоскости
                    let id = self.id("p");
                    let _ = writeln!(
                        self.defs,
                        "<pattern id=\"{id}\" patternUnits=\"userSpaceOnUse\" width=\"{w}\" height=\"{h}\" patternTransform=\"{}\"><image width=\"{w}\" height=\"{h}\" xlink:href=\"{href}\"/></pattern>",
                        matrix(*transform)
                    );
                    let _ = writeln!(self.body, "<path d=\"{d}\" fill=\"url(#{id})\"{opacity}{white}{rule}/>");
                } else {
                    // штамп кисти и картинка в рамке — картинка, обрезанная контуром
                    let id = self.id("c");
                    let _ = writeln!(
                        self.defs,
                        "<clipPath id=\"{id}\"><path d=\"{d}\"{}/></clipPath>",
                        rule.replace("fill-rule", "clip-rule")
                    );
                    let _ = writeln!(
                        self.body,
                        "<image clip-path=\"url(#{id})\"{white} width=\"{w}\" height=\"{h}\" transform=\"{}\"{opacity} xlink:href=\"{href}\"/>",
                        matrix(*transform)
                    );
                }
            }
        }
    }
}

/// Число без лишних нулей (до 3 знаков).
fn num(v: f64) -> String {
    let s = format!("{:.3}", if v.abs() < 5e-4 { 0.0 } else { v });
    let s = s.trim_end_matches('0').trim_end_matches('.');
    if s == "-0" { "0".to_owned() } else { s.to_owned() }
}

fn matrix(t: Affine) -> String {
    let c = t.as_coeffs();
    format!("matrix({} {} {} {} {} {})", num(c[0]), num(c[1]), num(c[2]), num(c[3]), num(c[4]), num(c[5]))
}

fn path_data(path: &BezPath) -> String {
    let mut d = String::new();
    for el in path.elements() {
        let _ = match el {
            PathEl::MoveTo(p) => write!(d, "M{} {}", num(p.x), num(p.y)),
            PathEl::LineTo(p) => write!(d, "L{} {}", num(p.x), num(p.y)),
            PathEl::QuadTo(a, p) => write!(d, "Q{} {} {} {}", num(a.x), num(a.y), num(p.x), num(p.y)),
            PathEl::CurveTo(a, b, p) => {
                write!(d, "C{} {} {} {} {} {}", num(a.x), num(a.y), num(b.x), num(b.y), num(p.x), num(p.y))
            }
            PathEl::ClosePath => write!(d, "Z"),
        };
    }
    d
}

/// `#rrggbb` и прозрачность 0…1.
fn color(c: Rgba) -> (String, f64) {
    let [r, g, b, a] = c.to_rgba8();
    (format!("#{r:02x}{g:02x}{b:02x}"), f64::from(a) / 255.0)
}

const fn blend_css(blend: BlendMode) -> Option<&'static str> {
    Some(match blend {
        BlendMode::Normal => return None,
        BlendMode::Multiply => "multiply",
        BlendMode::Screen => "screen",
        BlendMode::Overlay => "overlay",
        BlendMode::Darken => "darken",
        BlendMode::Lighten => "lighten",
        BlendMode::ColorDodge => "color-dodge",
        BlendMode::ColorBurn => "color-burn",
        BlendMode::HardLight => "hard-light",
        BlendMode::SoftLight => "soft-light",
        BlendMode::Difference => "difference",
        BlendMode::Exclusion => "exclusion",
        BlendMode::Hue => "hue",
        BlendMode::Saturation => "saturation",
        BlendMode::Color => "color",
        BlendMode::Luminosity => "luminosity",
    })
}

/// PNG из премультиплицированных пикселей.
fn png_data(pixels: &ud_model::Pixels) -> Option<Vec<u8>> {
    let mut pixmap = ud_render_cpu::tiny_skia::Pixmap::new(pixels.width(), pixels.height())?;
    pixmap.data_mut().copy_from_slice(pixels.data());
    pixmap.encode_png().ok()
}

fn base64(data: &[u8]) -> String {
    const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(data.len().div_ceil(3) * 4);
    for chunk in data.chunks(3) {
        let b = [chunk[0], *chunk.get(1).unwrap_or(&0), *chunk.get(2).unwrap_or(&0)];
        let n = (u32::from(b[0]) << 16) | (u32::from(b[1]) << 8) | u32::from(b[2]);
        for (i, shift) in [18, 12, 6, 0].into_iter().enumerate() {
            if i <= chunk.len() {
                out.push(T[((n >> shift) & 63) as usize] as char);
            } else {
                out.push('=');
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use kurbo::Shape;

    #[test]
    fn base64_matches_reference() {
        assert_eq!(base64(b""), "");
        assert_eq!(base64(b"f"), "Zg==");
        assert_eq!(base64(b"fo"), "Zm8=");
        assert_eq!(base64(b"foo"), "Zm9v");
        assert_eq!(base64(b"foobar"), "Zm9vYmFy");
    }

    #[test]
    fn solid_fill_and_layer_opacity() {
        let rect = Rect::new(0.0, 0.0, 10.0, 5.0).to_path(0.1);
        let ops = vec![
            DrawOp::PushLayer { blend: BlendMode::Multiply, opacity: 0.5, effects: Vec::new() },
            DrawOp::solid(rect, FillRule::NonZero, Rgba::from_rgba8([255, 0, 0, 255])),
            DrawOp::PopLayer,
        ];
        let (svg, effects) = document(&ops, Rect::new(0.0, 0.0, 10.0, 5.0), [20, 10]);
        assert!(!effects);
        assert!(svg.contains("width=\"20\" height=\"10\" viewBox=\"0 0 10 5\""), "{svg}");
        assert!(svg.contains("<g opacity=\"0.5\" style=\"mix-blend-mode:multiply;\">"), "{svg}");
        assert!(svg.contains("fill=\"#ff0000\""), "{svg}");
        assert!(svg.contains("M0 0L10 0L10 5L0 5Z"), "{svg}");
    }
}
