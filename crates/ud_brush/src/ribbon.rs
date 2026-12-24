//! Текстурная лента: картинка кисти изгибается вместе с путём.
//!
//! Рендеры умеют только аффинные картинки, поэтому изогнутая лента запекается в одну
//! растровую картинку. Каждый участок ломаной — полоса, края которой у вершин скошены
//! по биссектрисе; у острых поворотов снаружи встаёт веер. Где лента ложится сама на
//! себя, остаётся более плотный пиксель: перекрытия не темнеют, а внутри угла нет дыр.

use crate::{Placement, Polyline, PressureProfile, flatten, shift_side};
use kurbo::{BezPath, Point, Rect, Vec2};
use std::f64::consts::{FRAC_PI_2, PI};
use ud_model::{Pixels, StrokeAlign, TextureFlow};

/// Крупнее поворот — веер вместо скоса: скос вытянулся бы в длинный шип.
const MITER_LIMIT: f64 = FRAC_PI_2 + 0.2;
/// С какого поворота угол считается углом, а не изгибом кривой.
const CORNER: f64 = 0.17;
/// Пикселей на единицу документа не больше, чем столько.
const MAX_SCALE: f64 = 8.0;
/// Крупнее 1:1 лента печётся, пока картинка не больше этого.
const DETAIL_PIXELS: f64 = (1 << 20) as f64;
const MAX_PIXELS: f64 = (16 << 20) as f64;
const MAX_SIDE: f64 = 4096.0;

/// Запечённая лента: пиксель (0, 0) лежит в `origin` документа, пикселей на единицу — `scale`.
#[derive(Clone, Debug)]
pub struct Ribbon {
    pub pixels: Pixels,
    pub origin: Point,
    pub scale: f64,
}

/// Текстура, уменьшенная до толщины ленты: без этого мелкая лента рябит.
struct Texture {
    width: usize,
    height: usize,
    data: Vec<u8>,
    /// Ширина к высоте до уменьшения.
    aspect: f64,
}

impl Texture {
    /// `trim` — без прозрачных полей: иначе лента тоньше обводки и не доходит до концов пути.
    fn new(pixels: &Pixels, trim: bool) -> Option<Self> {
        let (w, h) = (pixels.width() as usize, pixels.height() as usize);
        let data = pixels.data();
        let (mut x0, mut y0, mut x1, mut y1) = (w, h, 0, 0);
        for (i, px) in data.as_chunks::<4>().0.iter().enumerate() {
            if px[3] > 8 {
                let (x, y) = (i % w, i / w);
                (x0, y0, x1, y1) = (x0.min(x), y0.min(y), x1.max(x + 1), y1.max(y + 1));
            }
        }
        if x1 <= x0 {
            return None;
        }
        if !trim {
            (x0, y0, x1, y1) = (0, 0, w, h);
        }
        let (width, height) = (x1 - x0, y1 - y0);
        let mut out = Vec::with_capacity(width * height * 4);
        for y in y0..y1 {
            out.extend_from_slice(&data[(y * w + x0) * 4..(y * w + x1) * 4]);
        }
        #[allow(clippy::cast_precision_loss)]
        let aspect = width as f64 / height as f64;
        Some(Self { width, height, data: out, aspect })
    }

    fn shrink_to(&mut self, height: f64) {
        #[allow(clippy::cast_precision_loss)]
        while self.height as f64 >= height * 2.0 && self.height > 1 && self.width > 1 {
            let (w, h) = (self.width.div_ceil(2), self.height.div_ceil(2));
            let mut out = Vec::with_capacity(w * h * 4);
            for y in 0..h {
                for x in 0..w {
                    let (xs, ys) =
                        ([x * 2, (x * 2 + 1).min(self.width - 1)], [y * 2, (y * 2 + 1).min(self.height - 1)]);
                    for c in 0..4 {
                        let sum: u16 = ys
                            .iter()
                            .flat_map(|&y| xs.iter().map(move |&x| (x, y)))
                            .map(|(x, y)| u16::from(self.data[(y * self.width + x) * 4 + c]))
                            .sum();
                        // среднее четырёх байтов помещается в байт
                        #[allow(clippy::cast_possible_truncation)]
                        out.push(((sum + 2) / 4) as u8);
                    }
                }
            }
            (self.width, self.height, self.data) = (w, h, out);
        }
    }

    /// Рыхлая кромка сверху и снизу в долях высоты: до строки, где краски уже почти столько же,
    /// сколько в самой плотной.
    fn ragged_edges(&self) -> [f64; 2] {
        const LIMIT: f64 = 0.3;
        let rows: Vec<u64> = self
            .data
            .chunks_exact(self.width * 4)
            .map(|row| row.as_chunks::<4>().0.iter().map(|px| u64::from(px[3])).sum())
            .collect();
        let dense = rows.iter().max().copied().unwrap_or(0) * 4 / 5;
        #[allow(clippy::cast_precision_loss)]
        let part = |n: Option<usize>| (n.unwrap_or(0) as f64 / rows.len() as f64).min(LIMIT);
        [part(rows.iter().position(|&r| r >= dense)), part(rows.iter().rev().position(|&r| r >= dense))]
    }

    /// Цвет в долях картинки, билинейно; `wrap` — за правым краем снова левый.
    fn sample(&self, u: f64, v: f64, wrap: bool) -> [f32; 4] {
        // Координаты ограничены размером картинки.
        #[allow(
            clippy::cast_possible_truncation,
            clippy::cast_possible_wrap,
            clippy::cast_sign_loss,
            clippy::cast_precision_loss
        )]
        let axis = |t: f64, n: usize, wrap: bool| {
            let p = t * n as f64 - 0.5;
            let i = p.floor();
            let at = |i: i64| if wrap { i.rem_euclid(n as i64) } else { i.clamp(0, n as i64 - 1) } as usize;
            (at(i as i64), at(i as i64 + 1), (p - i) as f32)
        };
        let (x0, x1, fx) = axis(u, self.width, wrap);
        let (y0, y1, fy) = axis(v, self.height, false);
        let px = |x: usize, y: usize, c: usize| f32::from(self.data[(y * self.width + x) * 4 + c]);
        std::array::from_fn(|c| {
            let top = px(x0, y0, c) * (1.0 - fx) + px(x1, y0, c) * fx;
            let bottom = px(x0, y1, c) * (1.0 - fx) + px(x1, y1, c) * fx;
            top * (1.0 - fy) + bottom * fy
        })
    }
}

/// Какое место картинки попадает на длину `s` пути.
#[derive(Clone, Copy, Debug)]
enum Along {
    /// Картинка целиком на весь путь.
    Whole { total: f64 },
    /// Целое число повторов подряд.
    Repeat { piece: f64 },
    /// Концы картинки — на концах пути, середина повторяется туда и обратно:
    /// соседние куски стыкуются без шва у любой картинки.
    Stroke { total: f64, cap: f64, piece: f64, unit: f64 },
}

impl Along {
    /// `unit` — длина картинки на пути в её пропорциях.
    fn new(flow: TextureFlow, total: f64, unit: f64, width: f64, closed: bool) -> Self {
        let whole = Self::Whole { total };
        match flow {
            TextureFlow::Pattern => Self::Repeat { piece: total / (total / unit).round().max(1.0) },
            TextureFlow::Stroke => {
                let cap = width.min(unit / 3.0);
                let middle = unit - cap * 2.0;
                let room = if closed { total } else { total - cap * 2.0 };
                if room < middle * 0.5 {
                    return whole;
                }
                // нечётное число проходов приводит к концу картинки, чётное замыкает кольцо
                let odd = if closed { 0.0 } else { 1.0 };
                let count = (((room / middle - odd) / 2.0).round() * 2.0 + odd).max(2.0 - odd);
                let start = if closed { 0.0 } else { cap };
                Self::Stroke { total, cap: start, piece: room / count, unit }
            }
            TextureFlow::Stretch | TextureFlow::Stamps => whole,
        }
    }

    /// Доля ширины картинки.
    fn at(self, s: f64, width: f64) -> f64 {
        match self {
            Self::Whole { total } => s / total,
            Self::Repeat { piece } => (s / piece).rem_euclid(1.0),
            Self::Stroke { total, cap, piece, unit } => {
                if s < cap {
                    return s / unit;
                }
                if s > total - cap {
                    return 1.0 - (total - s) / unit;
                }
                let edge = width.min(unit / 3.0) / unit;
                let turn = ((s - cap) / piece).rem_euclid(2.0);
                let f = if turn < 1.0 { turn } else { 2.0 - turn };
                edge + f * (1.0 - edge * 2.0)
            }
        }
    }
}

/// Вершина ленты в пикселях картинки.
#[derive(Clone, Copy, Debug)]
struct Joint {
    pos: Point,
    half: f64,
    /// Поворот пути в вершине, радианы; плюс — в сторону нормали.
    turn: f64,
    /// Длина пути до вершины и после её веера, единицы документа.
    before: f64,
    after: f64,
}

impl Joint {
    fn is_fan(&self) -> bool {
        self.turn.abs() > MITER_LIMIT
    }

    /// Наклон скоса для отступа `off`: на столько край участка сдвинут на единицу отступа от
    /// оси. У веера скошена только внутренняя сторона, и лишь когда лента `shift` лежит на ней:
    /// иначе квадратный торец вылез бы за соседнюю сторону угла.
    fn miter(&self, shift: f64, off: f64) -> f64 {
        let inner = self.turn * shift > 0.0 && self.turn * off > 0.0;
        if self.is_fan() && !inner { 0.0 } else { (self.turn / 2.0).tan() }
    }
}

fn turn_between(a: Vec2, b: Vec2) -> f64 {
    a.cross(b).atan2(a.dot(b))
}

/// Точки у углов: растяжение картинки остаётся рядом с углом, а не идёт по всей стороне.
/// У сдвинутой ленты (`shifted`) скос глубже — на всю её ширину, и точка встаёт за ним.
fn split_near_corners(line: &mut Polyline, width: f64, shifted: bool) {
    let pts = &line.points;
    let n = pts.len();
    // на сколько отступить от вершины; `None` — не угол
    let corner = |i: usize| {
        if !line.closed && (i == 0 || i == n - 1) {
            return None;
        }
        let (prev, next) = (pts[(i + n - 1) % n], pts[(i + 1) % n]);
        let turn = turn_between(pts[i] - prev, next - pts[i]).abs();
        let depth = if shifted { (turn / 2.0).tan().max(1.0) } else { 1.0 };
        (turn > CORNER).then_some(width * depth)
    };
    let mut out = Vec::with_capacity(n * 2);
    for i in 0..n {
        out.push(pts[i]);
        let j = (i + 1) % n;
        if j == 0 && !line.closed {
            break;
        }
        let len = pts[i].distance(pts[j]);
        let (from, to) = (corner(i), corner(j));
        if len > from.unwrap_or(width) + to.unwrap_or(width) {
            out.extend(from.map(|d| pts[i].lerp(pts[j], d / len)));
            out.extend(to.map(|d| pts[i].lerp(pts[j], 1.0 - d / len)));
        } else if (from.is_some() || to.is_some()) && len > width * 0.5 {
            out.push(pts[i].midpoint(pts[j]));
        }
    }
    line.points = out;
}

/// Лента `texture` шириной `width` вдоль `path`. `None` — рисовать нечего.
#[must_use]
pub fn ribbon(
    path: &BezPath,
    width: f64,
    texture: &Pixels,
    flow: TextureFlow,
    pressure: Option<&PressureProfile>,
    place: Placement,
    tolerance: f64,
) -> Option<Ribbon> {
    if width <= 1e-3 {
        return None;
    }
    let mut texture = Texture::new(texture, flow != TextureFlow::Pattern)?;
    let lines = flatten(path, tolerance);
    // скос на пределе выходит за полуширину в 1/cos(половины угла) раз
    let outward = if place.align == StrokeAlign::Center { width * 0.5 } else { width };
    let reach = outward / (MITER_LIMIT / 2.0).cos() + 1.0;
    let area = lines
        .iter()
        .flat_map(|l| &l.points)
        .map(|&p| Rect::from_center_size(p, (reach * 2.0, reach * 2.0)))
        .reduce(|a, b| a.union(b))?;
    let detail = f64::from(u32::try_from(texture.height).ok()?) / width;
    let scale = detail
        .clamp(1.0, MAX_SCALE)
        .min((DETAIL_PIXELS / area.area()).sqrt().max(1.0))
        .min((MAX_PIXELS / area.area()).sqrt())
        .min(MAX_SIDE / area.width().max(area.height()));
    let edges = texture.ragged_edges();
    texture.shrink_to(width * scale);

    let mut canvas = Canvas::new((area.width() * scale).ceil(), (area.height() * scale).ceil());
    for mut line in lines {
        normalize(&mut line, width);
        // Снаружи к контуру прилегает плотный край картинки, а бахрома ложится на заливку:
        // иначе между ними просвечивал бы фон.
        let side = shift_side(&line, path, place);
        let ragged = if place.align == StrokeAlign::Outside { edges[usize::from(side < 0.0)] } else { 0.0 };
        let shift = side * (1.0 - 2.0 * ragged);
        if pressure.is_some() {
            line.resample(tolerance);
        }
        split_near_corners(&mut line, width, side != 0.0);
        let style = Style { width, flow, pressure, shift };
        draw(&line, &texture, style, (area.origin(), scale), &mut canvas);
    }
    let (pixels, [x, y]) = canvas.finish()?;
    Some(Ribbon { pixels, origin: area.origin() + Vec2::new(x, y) / scale, scale })
}

/// Совпавшие концы — тоже замкнутый путь (так приходит эллипс); щелчок без движения —
/// мазок длиной в толщину.
fn normalize(line: &mut Polyline, width: f64) {
    let pts = &mut line.points;
    if !line.closed && pts.len() > 3 && pts[0].distance(pts[pts.len() - 1]) < 1e-6 {
        pts.pop();
        line.closed = true;
    }
    if pts.len() < 3 {
        line.closed = false;
    }
    if let [p] = pts[..] {
        *pts = vec![p - Vec2::new(width * 0.5, 0.0), p + Vec2::new(width * 0.5, 0.0)];
    }
}

fn joints(
    line: &Polyline,
    width: f64,
    pressure: Option<&PressureProfile>,
    (origin, scale): (Point, f64),
) -> (Vec<Joint>, f64) {
    let pts = &line.points;
    let n = pts.len();
    let segments = if line.closed { n } else { n - 1 };
    let length: f64 = (0..segments).map(|i| pts[i].distance(pts[(i + 1) % n])).sum();
    let mut out = Vec::with_capacity(n);
    // `walked` — по самому пути (нажим), `s` — вместе с веерами (картинка)
    let (mut walked, mut s) = (0.0, 0.0);
    for i in 0..n {
        let inner = line.closed || (i > 0 && i < n - 1);
        let turn = if inner { turn_between(pts[i] - pts[(i + n - 1) % n], pts[(i + 1) % n] - pts[i]) } else { 0.0 };
        let half = width * 0.5 * pressure.map_or(1.0, |p| p.factor(if length > 0.0 { walked / length } else { 0.0 }));
        let before = s;
        if turn.abs() > MITER_LIMIT {
            s += half * turn.abs() * 0.5;
        }
        out.push(Joint { pos: ((pts[i] - origin) * scale).to_point(), half: half * scale, turn, before, after: s });
        if i < segments {
            let len = pts[i].distance(pts[(i + 1) % n]);
            walked += len;
            s += len;
        }
    }
    (out, s)
}

/// Как лента идёт вдоль одного подпути.
#[derive(Clone, Copy, Debug)]
struct Style<'a> {
    width: f64,
    flow: TextureFlow,
    pressure: Option<&'a PressureProfile>,
    /// Сдвиг середины ленты вдоль нормали в долях полуширины.
    shift: f64,
}

fn draw(line: &Polyline, texture: &Texture, style: Style<'_>, place: (Point, f64), canvas: &mut Canvas) {
    let Style { width, flow, pressure, shift } = style;
    let (joints, total) = joints(line, width, pressure, place);
    if joints.len() < 2 || total < 1e-9 {
        return;
    }
    let along = Along::new(flow, total, texture.aspect * width, width, line.closed);
    let wrap = flow == TextureFlow::Pattern;
    let color = |s: f64, v: f64| texture.sample(along.at(s, width), (v.clamp(-1.0, 1.0) + 1.0) * 0.5, wrap);
    let n = joints.len();
    let last = if line.closed { n } else { n - 1 };
    for i in 0..last {
        let (a, b) = (joints[i], joints[(i + 1) % n]);
        let end = if i + 1 == n { total } else { b.before };
        let d = b.pos - a.pos;
        let len = d.hypot();
        if len < 1e-9 {
            continue;
        }
        let dir = d / len;
        let normal = dir.turn_90();
        let (open_start, open_end) = (!line.closed && i == 0, !line.closed && i + 1 == last);
        let half = a.half.max(b.half);
        let (low, high) = (half * (shift - 1.0) - 0.5, half * (shift + 1.0) + 0.5);
        let half = high.max(-low);
        // скос веера только укорачивает участок, наружу его торец прямой
        let outer = |j: &Joint| if j.is_fan() { 0.0 } else { j.miter(shift, 0.0).abs() };
        let from = -half * outer(&a) - 0.5;
        let to = len + half * outer(&b) + 0.5;
        let corners = [(from, low), (to, low), (to, high), (from, high)].map(|(t, w)| a.pos + dir * t + normal * w);
        canvas.fill(&corners, |p| {
            let r = p - a.pos;
            let (t, off) = (r.dot(dir), r.dot(normal));
            let (start, stop) = (off * a.miter(shift, off), len - off * b.miter(shift, off));
            if stop - start < 1e-9 {
                return None;
            }
            let mut cover = 1.0_f64;
            let mut f = (t - start) / (stop - start);
            // свободные концы сглажены, стыки участков точные: пиксель берёт один из соседей
            if open_start {
                cover = cover.min(t + 0.5);
                f = f.max(0.0);
            }
            if open_end {
                cover = cover.min(len - t + 0.5);
                f = f.min(1.0);
            }
            if !(-1e-9..=1.0 + 1e-9).contains(&f) {
                return None;
            }
            let half = a.half + (b.half - a.half) * f;
            let across = off - shift * half;
            cover = cover.min(half + 0.5 - across.abs());
            (cover > 0.0).then(|| (color(a.after + (end - a.after) * f, across / half.max(1e-6)), cover))
        });
    }
    for (i, joint) in joints.iter().enumerate().filter(|(_, j)| j.is_fan()) {
        let before = joint.pos - joints[(i + n - 1) % n].pos;
        // веер — снаружи поворота
        let side = -joint.turn.signum();
        let first = before.normalize().turn_90() * side;
        let r = joint.half * (1.0 + shift.abs()) + 0.5;
        let corners = [(-r, -r), (r, -r), (r, r), (-r, r)].map(|(x, y)| joint.pos + Vec2::new(x, y));
        canvas.fill(&corners, |p| {
            let d = p - joint.pos;
            let angle = turn_between(first, d) * joint.turn.signum();
            // разворот почти на 180° приходит к границе ±π с обеих сторон
            let angle = if angle < -PI + 1e-6 { PI } else { angle };
            let f = angle / joint.turn.abs();
            let across = side * d.hypot() - shift * joint.half;
            let cover = (joint.half + 0.5 - across.abs()).min(1.0);
            (cover > 0.0 && (-1e-9..=1.0 + 1e-9).contains(&f))
                .then(|| (color(joint.before + (joint.after - joint.before) * f, across / joint.half.max(1e-6)), cover))
        });
    }
}

struct Canvas {
    width: usize,
    height: usize,
    data: Vec<u8>,
}

impl Canvas {
    fn new(width: f64, height: f64) -> Self {
        // Размеры положительны и не больше `MAX_SIDE`.
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let (width, height) = (width.max(1.0) as usize, height.max(1.0) as usize);
        Self { width, height, data: vec![0; width * height * 4] }
    }

    /// Обходит пиксели выпуклого четырёхугольника; остаётся более плотный пиксель.
    fn fill(&mut self, corners: &[Point; 4], color: impl Fn(Point) -> Option<([f32; 4], f64)>) {
        let clamp = |v: f64, n: usize| {
            // Значение ограничено размером картинки.
            #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss, clippy::cast_precision_loss)]
            let v = v.clamp(0.0, n as f64) as usize;
            v
        };
        let top = corners.iter().map(|p| p.y).fold(f64::INFINITY, f64::min);
        let bottom = corners.iter().map(|p| p.y).fold(f64::NEG_INFINITY, f64::max);
        for y in clamp(top.floor(), self.height)..clamp(bottom.ceil(), self.height) {
            #[allow(clippy::cast_precision_loss)]
            let (row, cy) = (y as f64, y as f64 + 0.5);
            // границы строки: рёбра, задевающие её полосу высотой в пиксель
            let (mut x0, mut x1) = (f64::INFINITY, f64::NEG_INFINITY);
            for i in 0..4 {
                let (a, b) = (corners[i], corners[(i + 1) % 4]);
                let (lo, hi) = (a.y.min(b.y).max(row), a.y.max(b.y).min(row + 1.0));
                if lo > hi {
                    continue;
                }
                let at =
                    |y: f64| if (b.y - a.y).abs() < 1e-12 { a.x } else { a.x + (b.x - a.x) * (y - a.y) / (b.y - a.y) };
                let flat = if (b.y - a.y).abs() < 1e-12 { b.x } else { at(hi) };
                x0 = x0.min(at(lo)).min(flat);
                x1 = x1.max(at(lo)).max(flat);
            }
            if x0 > x1 {
                continue;
            }
            for x in clamp(x0.floor(), self.width)..clamp(x1.ceil(), self.width) {
                #[allow(clippy::cast_precision_loss)]
                let Some((rgba, cover)) = color(Point::new(x as f64 + 0.5, cy)) else { continue };
                #[allow(clippy::cast_possible_truncation)]
                let cover = cover.clamp(0.0, 1.0) as f32;
                // Каналы — средние байтов, помноженные на долю.
                #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
                let px = rgba.map(|c| (c * cover).round() as u8);
                let at = (y * self.width + x) * 4;
                if px[3] > self.data[at + 3] {
                    self.data[at..at + 4].copy_from_slice(&px);
                }
            }
        }
    }

    /// Картинка без пустых полей и её левый верхний угол; кромка в прозрачный пиксель
    /// остаётся, чтобы край сглаживался при увеличении.
    fn finish(self) -> Option<(Pixels, [f64; 2])> {
        let (mut x0, mut y0, mut x1, mut y1) = (self.width, self.height, 0, 0);
        for (i, px) in self.data.as_chunks::<4>().0.iter().enumerate() {
            if px[3] > 0 {
                let (x, y) = (i % self.width, i / self.width);
                (x0, y0, x1, y1) = (x0.min(x), y0.min(y), x1.max(x), y1.max(y));
            }
        }
        if x0 > x1 {
            return None;
        }
        let (x0, y0) = (x0.saturating_sub(1), y0.saturating_sub(1));
        let (x1, y1) = ((x1 + 2).min(self.width), (y1 + 2).min(self.height));
        let mut data = Vec::with_capacity((x1 - x0) * (y1 - y0) * 4);
        for y in y0..y1 {
            data.extend_from_slice(&self.data[(y * self.width + x0) * 4..(y * self.width + x1) * 4]);
        }
        let size = |n: usize| u32::try_from(n).ok();
        #[allow(clippy::cast_precision_loss)]
        let origin = [x0 as f64, y0 as f64];
        Some((Pixels::new(size(x1 - x0)?, size(y1 - y0)?, data)?, origin))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Полоса `w × h`: красный растёт слева направо, зелёный — сверху вниз.
    fn strip(w: u32, h: u32) -> Pixels {
        #[allow(clippy::cast_possible_truncation)]
        let data = (0..h)
            .flat_map(|y| (0..w).flat_map(move |x| [(x * 255 / (w - 1)) as u8, (y * 255 / (h - 1)) as u8, 0, 255]))
            .collect();
        Pixels::new(w, h, data).unwrap()
    }

    fn poly(points: &[(f64, f64)], closed: bool) -> BezPath {
        let mut p = BezPath::new();
        p.move_to(points[0]);
        points[1..].iter().for_each(|&q| p.line_to(q));
        if closed {
            p.close_path();
        }
        p
    }

    fn at(r: &Ribbon, x: f64, y: f64) -> [u8; 4] {
        let p = (Point::new(x, y) - r.origin) * r.scale;
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let (x, y) = (p.x.floor() as i64, p.y.floor() as i64);
        let (w, h) = (i64::from(r.pixels.width()), i64::from(r.pixels.height()));
        if x < 0 || y < 0 || x >= w || y >= h {
            return [0; 4];
        }
        let i = usize::try_from((y * w + x) * 4).unwrap();
        r.pixels.data()[i..i + 4].try_into().unwrap()
    }

    #[test]
    fn square_corners_are_filled_and_follow_the_path() {
        let path = poly(&[(0.0, 0.0), (200.0, 0.0), (200.0, 200.0), (0.0, 200.0)], true);
        for flow in [TextureFlow::Stroke, TextureFlow::Pattern, TextureFlow::Stretch] {
            let r = ribbon(&path, 20.0, &strip(100, 20), flow, None, Placement::default(), 0.05).unwrap();
            // сплошная рамка до самых внешних углов, середина пустая
            for i in -9..=209 {
                let t = f64::from(i);
                for off in [-9.0, 0.0, 9.0] {
                    for (x, y) in [(t, off), (t, 200.0 + off), (off, t), (200.0 + off, t)] {
                        assert_eq!(at(&r, x, y)[3], 255, "{flow:?} {x} {y}");
                    }
                }
            }
            assert_eq!(at(&r, 100.0, 100.0)[3], 0);
            // верх картинки — снаружи на каждой стороне: лента повернулась вместе с путём
            for (x, y) in [(100.0, -8.0), (208.0, 100.0), (100.0, 208.0), (-8.0, 100.0)] {
                assert!(at(&r, x, y)[1] < 60, "{flow:?} {x} {y}: {:?}", at(&r, x, y));
            }
        }
    }

    #[test]
    fn stroke_keeps_ends_and_has_no_jumps() {
        let path = poly(&[(0.0, 0.0), (1000.0, 0.0)], false);
        let r = ribbon(&path, 20.0, &strip(100, 20), TextureFlow::Stroke, None, Placement::default(), 0.05).unwrap();
        assert!(at(&r, 1.0, 0.0)[0] < 10 && at(&r, 999.0, 0.0)[0] > 245);
        let reds: Vec<i32> = (1..999).map(|x| i32::from(at(&r, f64::from(x), 0.0)[0])).collect();
        assert!(reds.windows(2).all(|w| (w[0] - w[1]).abs() < 8), "швов нет");
    }

    #[test]
    fn hairpin_and_tight_curve_have_no_holes() {
        let hairpin = poly(&[(0.0, 0.0), (100.0, 0.0), (0.0, 6.0)], false);
        let r = ribbon(&hairpin, 20.0, &strip(60, 20), TextureFlow::Stroke, None, Placement::default(), 0.05).unwrap();
        for x in 10..108 {
            assert_eq!(at(&r, f64::from(x), 1.0)[3], 255, "{x}");
        }
        let mut curl = BezPath::new();
        curl.move_to((0.0, 0.0));
        curl.curve_to((40.0, 0.0), (40.0, 10.0), (0.0, 10.0));
        let r = ribbon(&curl, 24.0, &strip(60, 20), TextureFlow::Stroke, None, Placement::default(), 0.05).unwrap();
        for x in 2..30 {
            for y in -8..18 {
                assert_eq!(at(&r, f64::from(x), f64::from(y))[3], 255, "{x} {y}");
            }
        }
    }

    #[test]
    fn transparent_margins_are_ignored() {
        let mut data = vec![0u8; 40 * 40 * 4];
        for y in 15..25 {
            for x in 5..35 {
                data[(y * 40 + x) * 4 + 3] = 255;
            }
        }
        let px = Pixels::new(40, 40, data).unwrap();
        let r = ribbon(
            &poly(&[(0.0, 0.0), (90.0, 0.0)], false),
            20.0,
            &px,
            TextureFlow::Stroke,
            None,
            Placement::default(),
            0.05,
        )
        .unwrap();
        assert!(at(&r, 1.0, 9.0)[3] > 200 && at(&r, 89.0, -9.0)[3] > 200);
    }

    #[test]
    fn placement_puts_the_band_inside_or_outside() {
        use ud_model::FillRule;
        let square = |a: f64, b: f64| [(a, a), (b, a), (b, b), (a, b)];
        let mut path = poly(&square(0.0, 200.0), true);
        path.extend(poly(&square(60.0, 140.0), true));
        let texture = strip(100, 20);
        let solid = |align, x: f64, y: f64| {
            let place = Placement { align, rule: FillRule::EvenOdd };
            at(&ribbon(&path, 20.0, &texture, TextureFlow::Stroke, None, place, 0.05).unwrap(), x, y)[3] > 200
        };
        // у дыры внутренняя сторона — снаружи неё, хотя обход тот же
        for (inside, outside) in
            [((100.0, 15.0), (100.0, -15.0)), ((100.0, 45.0), (100.0, 75.0)), ((15.0, 15.0), (-15.0, -15.0))]
        {
            for (align, yes, no) in [(StrokeAlign::Inside, inside, outside), (StrokeAlign::Outside, outside, inside)] {
                assert!(solid(align, yes.0, yes.1), "{align:?} {yes:?}");
                assert!(!solid(align, no.0, no.1), "{align:?} {no:?}");
            }
        }
    }

    #[test]
    fn ragged_edge_overlaps_the_shape() {
        // верхние 4 строки из 20 — бахрома через пиксель
        let data = (0..20)
            .flat_map(|y| (0..100).flat_map(move |x| [0, 0, 0, if y >= 4 || (x + y) % 2 == 0 { 255 } else { 0 }]));
        let texture = Pixels::new(100, 20, data.collect()).unwrap();
        let path = poly(&[(0.0, 0.0), (200.0, 0.0), (200.0, 200.0), (0.0, 200.0)], true);
        let place = Placement { align: StrokeAlign::Outside, ..Placement::default() };
        // вправо по верхней стороне: картинка снаружи, к контуру низом — он плотный
        let r = ribbon(&path, 20.0, &texture, TextureFlow::Stroke, None, place, 0.05).unwrap();
        assert_eq!((at(&r, 100.0, -1.0)[3], at(&r, 100.0, 2.0)[3]), (255, 0));
        // в обратную сторону к контуру обращена бахрома: она заходит на фигуру
        let back = poly(&[(0.0, 0.0), (0.0, 200.0), (200.0, 200.0), (200.0, 0.0)], true);
        let r = ribbon(&back, 20.0, &texture, TextureFlow::Stroke, None, place, 0.05).unwrap();
        assert_eq!(at(&r, 100.0, -1.0)[3], 255, "у контура плотно");
        assert!((90..110).any(|x| at(&r, f64::from(x), 2.0)[3] > 100), "бахрома на фигуре");
    }

    #[test]
    fn inside_band_stays_inside_sharp_corners() {
        let path = poly(&[(0.0, 0.0), (300.0, 0.0), (300.0, 120.0)], true);
        let place = Placement { align: StrokeAlign::Inside, ..Placement::default() };
        let r = ribbon(&path, 20.0, &strip(100, 20), TextureFlow::Stroke, None, place, 0.05).unwrap();
        for y in -30..150 {
            for x in -30..330 {
                let (x, y) = (f64::from(x), f64::from(y));
                let outside = y < -1.5 || x > 301.5 || y > x * 0.4 + 1.5;
                assert!(!outside || at(&r, x, y)[3] == 0, "{x} {y}");
            }
        }
        assert!(at(&r, 20.0, 3.0)[3] > 200, "остриё закрыто");
    }
}
