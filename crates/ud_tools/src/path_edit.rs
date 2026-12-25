//! Разрезание контура в узле и соединение двух узлов в один
//! («Ножницы» и «Соединить» в Illustrator).
//!
//! Операции написаны один раз для узлов Безье и для контрольных точек
//! B-сплайна через типаж [`Vertex`].

use kurbo::{CubicBez, ParamCurve, ParamCurveNearest, Point, Vec2};
use ud_model::command::{AddNode, RemoveNode, SetGeometry};
use ud_model::{BSpline, BezierNode, BezierPath, Command, Document, Geometry, Node, NodeId, NodeType};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PathEditError {
    /// Фигура не редактируется по узлам или узел не выбран.
    NoNode,
    /// Открытый контур нельзя разрезать в крайнем узле.
    AtEnd,
    /// Соединяются только соседние узлы или концы открытого контура.
    NotNeighbours,
    /// После соединения в контуре останется слишком мало узлов.
    TooFewNodes,
    /// Для соединения контуров нужны ровно два открытых контура.
    NeedTwoOpenPaths,
}

impl PathEditError {
    /// Текст для строки состояния.
    #[must_use]
    pub const fn message(self) -> &'static str {
        match self {
            Self::NoNode => "Выберите узел контура инструментом «Узлы»",
            Self::AtEnd => "Это конец контура — разрезать нечего",
            Self::NotNeighbours => "Соединяются соседние узлы или два конца контура",
            Self::TooFewNodes => "В контуре останется слишком мало узлов",
            Self::NeedTwoOpenPaths => "Выделите два открытых контура или два узла одного контура",
        }
    }
}

/// Результат разрезания: замкнутый контур размыкается, открытый делится на два.
#[derive(Clone, Debug, PartialEq)]
pub enum Split {
    Opened(Geometry),
    Parts(Geometry, Geometry),
}

/// Минимум узлов, при котором контур ещё имеет смысл.
#[must_use]
pub const fn min_nodes(closed: bool) -> usize {
    if closed { 3 } else { 2 }
}

/// Точка контура: узел Безье с ручками или контрольная точка B-сплайна.
trait Vertex: Clone {
    fn pos(&self) -> Point;
    /// Узел стал началом открытого контура: входящая ручка больше не нужна.
    fn drop_in(&mut self) {}
    /// Узел стал концом открытого контура.
    fn drop_out(&mut self) {}
    /// Один узел вместо двух: посередине, вход от `a`, выход от `b`.
    fn merge(a: &Self, b: &Self) -> Self;
    /// Направление обхода сменилось.
    fn reverse(&mut self) {}
}

impl Vertex for BezierNode {
    fn pos(&self) -> Point {
        self.pos
    }

    fn drop_in(&mut self) {
        self.handle_in = Vec2::ZERO;
    }

    fn drop_out(&mut self) {
        self.handle_out = Vec2::ZERO;
    }

    fn merge(a: &Self, b: &Self) -> Self {
        // Ручки двух узлов почти никогда не коллинеарны: узел-излом их не трогает.
        Self { pos: a.pos.midpoint(b.pos), handle_in: a.handle_in, handle_out: b.handle_out, kind: NodeType::Corner }
    }

    fn reverse(&mut self) {
        std::mem::swap(&mut self.handle_in, &mut self.handle_out);
    }
}

impl Vertex for Point {
    fn pos(&self) -> Point {
        *self
    }

    fn merge(a: &Self, b: &Self) -> Self {
        a.midpoint(*b)
    }
}

type Parts<T> = (Vec<T>, Option<Vec<T>>);

fn split_chain<T: Vertex>(pts: &[T], closed: bool, i: usize) -> Result<Parts<T>, PathEditError> {
    let n = pts.len();
    if i >= n {
        return Err(PathEditError::NoNode);
    }
    if closed {
        // Обход начинается и заканчивается в разрезанном узле.
        let mut out: Vec<T> = pts[i..].iter().chain(&pts[..=i]).cloned().collect();
        out[0].drop_in();
        out[n].drop_out();
        return Ok((out, None));
    }
    if i == 0 || i + 1 == n {
        return Err(PathEditError::AtEnd);
    }
    let mut head = pts[..=i].to_vec();
    head[i].drop_out();
    let mut tail = pts[i..].to_vec();
    tail[0].drop_in();
    Ok((head, Some(tail)))
}

/// Сливает узлы `i` и `j`; возвращает индекс нового узла.
fn merge_chain<T: Vertex>(pts: &mut Vec<T>, closed: &mut bool, i: usize, j: usize) -> Result<usize, PathEditError> {
    let n = pts.len();
    let (lo, hi) = (i.min(j), i.max(j));
    if hi >= n || lo == hi {
        return Err(PathEditError::NoNode);
    }
    // Сосед через шов: у замкнутого контура это сегмент, у открытого — замыкание.
    let across_seam = lo == 0 && hi == n - 1 && hi != 1;
    if hi != lo + 1 && !across_seam {
        return Err(PathEditError::NotNeighbours);
    }
    let closes = across_seam && !*closed;
    if n - 1 < min_nodes(*closed || closes) {
        return Err(PathEditError::TooFewNodes);
    }
    if across_seam {
        pts[0] = T::merge(&pts[hi], &pts[0]);
        pts.pop();
        *closed = true;
        Ok(0)
    } else {
        pts[lo] = T::merge(&pts[lo], &pts[hi]);
        pts.remove(hi);
        Ok(lo)
    }
}

fn reversed<T: Vertex>(mut pts: Vec<T>) -> Vec<T> {
    pts.reverse();
    pts.iter_mut().for_each(Vertex::reverse);
    pts
}

/// Склеивает два открытых контура в ближайших концах, сливая их в один узел.
fn join_chains<T: Vertex>(a: Vec<T>, b: Vec<T>) -> Vec<T> {
    let end = |pts: &[T], first: bool| if first { pts[0].pos() } else { pts[pts.len() - 1].pos() };
    // (развернуть a, развернуть b): стык — конец a и начало b после разворота.
    let (flip_a, flip_b) = [(false, false), (false, true), (true, false), (true, true)]
        .into_iter()
        .min_by(|&(fa, fb), &(ga, gb)| {
            let d = |ra: bool, rb: bool| end(&a, ra).distance(end(&b, !rb));
            d(fa, fb).total_cmp(&d(ga, gb))
        })
        .expect("четыре варианта");
    let a = if flip_a { reversed(a) } else { a };
    let b = if flip_b { reversed(b) } else { b };
    let mut out = a;
    let last = out.pop().expect("в контуре есть узлы");
    out.push(T::merge(&last, &b[0]));
    out.extend(b.into_iter().skip(1));
    out
}

/// Разрезает геометрию в узле `i`.
pub fn split(geometry: &Geometry, i: usize) -> Result<Split, PathEditError> {
    match geometry {
        Geometry::Bezier(path) => Ok(match split_chain(&path.nodes, path.closed, i)? {
            (nodes, None) => Split::Opened(Geometry::Bezier(BezierPath { nodes, closed: false })),
            (head, Some(tail)) => Split::Parts(
                Geometry::Bezier(BezierPath { nodes: head, closed: false }),
                Geometry::Bezier(BezierPath { nodes: tail, closed: false }),
            ),
        }),
        Geometry::BSpline(spline) => Ok(match split_chain(&spline.ctrl, spline.closed, i)? {
            (ctrl, None) => Split::Opened(Geometry::BSpline(BSpline { ctrl, closed: false })),
            (head, Some(tail)) => Split::Parts(
                Geometry::BSpline(BSpline { ctrl: head, closed: false }),
                Geometry::BSpline(BSpline { ctrl: tail, closed: false }),
            ),
        }),
        _ => Err(PathEditError::NoNode),
    }
}

/// Сливает два узла одного контура; возвращает геометрию и индекс нового узла.
pub fn merge(geometry: &Geometry, i: usize, j: usize) -> Result<(Geometry, usize), PathEditError> {
    match geometry.clone() {
        Geometry::Bezier(mut path) => {
            let index = merge_chain(&mut path.nodes, &mut path.closed, i, j)?;
            Ok((Geometry::Bezier(path), index))
        }
        Geometry::BSpline(mut spline) => {
            let index = merge_chain(&mut spline.ctrl, &mut spline.closed, i, j)?;
            Ok((Geometry::BSpline(spline), index))
        }
        _ => Err(PathEditError::NoNode),
    }
}

/// Команды разрезания фигуры `id` в узле `i`: вторая часть встаёт над исходной.
pub fn split_commands(doc: &Document, id: NodeId, i: usize) -> Result<Vec<Box<dyn Command>>, PathEditError> {
    let (geometry, style) = doc.shape(id).ok_or(PathEditError::NoNode)?;
    Ok(match split(&geometry.to_editable(), i)? {
        Split::Opened(g) => vec![Box::new(SetGeometry::new(id, g))],
        Split::Parts(head, tail) => {
            let (name, opacity) = doc.node(id).map_or_else(|| (String::new(), 1.0), |n| (n.name.clone(), n.opacity));
            let (parent, index) = doc.position_of(id).ok_or(PathEditError::NoNode)?;
            let part = Node::shape(name, tail, style.clone()).with_opacity(opacity);
            vec![
                Box::new(SetGeometry::new(id, head)),
                Box::new(AddNode::new("разрезание", part, parent, Some(index + 1))),
            ]
        }
    })
}

/// Открытый контур фигуры: B-сплайн как есть, остальное — узлами Безье.
fn open_path(doc: &Document, id: NodeId) -> Option<Geometry> {
    match doc.shape(id)?.0.to_editable() {
        g @ Geometry::BSpline(BSpline { closed: false, .. }) => Some(g),
        Geometry::Bezier(path) if !path.closed && path.nodes.len() >= 2 => Some(Geometry::Bezier(path)),
        _ => None,
    }
}

fn as_bezier(geometry: Geometry) -> BezierPath {
    match geometry {
        Geometry::Bezier(path) => path,
        other => BezierPath::from_bezpath(&other.to_bezpath()),
    }
}

/// Соединяет два выделенных открытых контура в ближайших концах.
/// Результат остаётся в нижней фигуре со своим оформлением, верхняя удаляется.
pub fn join_commands(doc: &Document, selection: &[NodeId]) -> Result<Vec<Box<dyn Command>>, PathEditError> {
    let ids: Vec<NodeId> = crate::pathfinder::paint_order(doc, selection);
    let [bottom, top] = ids[..] else { return Err(PathEditError::NeedTwoOpenPaths) };
    let (Some(a), Some(b)) = (open_path(doc, bottom), open_path(doc, top)) else {
        return Err(PathEditError::NeedTwoOpenPaths);
    };
    let joined = match (a, b) {
        (Geometry::BSpline(a), Geometry::BSpline(b)) => {
            Geometry::BSpline(BSpline { ctrl: join_chains(a.ctrl, b.ctrl), closed: false })
        }
        (a, b) => {
            Geometry::Bezier(BezierPath { nodes: join_chains(as_bezier(a).nodes, as_bezier(b).nodes), closed: false })
        }
    };
    Ok(vec![Box::new(SetGeometry::new(bottom, joined)), Box::new(RemoveNode::new(top))])
}

/// Вставка узла в ближайшую к `pos` точку контура без изменения формы.
/// Возвращает геометрию и индекс нового узла.
#[must_use]
pub fn insert_node(geometry: Geometry, pos: Point) -> (Geometry, usize) {
    match geometry {
        Geometry::Bezier(mut path) => {
            let n = path.nodes.len();
            let segments = if path.closed { n } else { n - 1 };
            let segment = |k: usize| {
                let (a, b) = (path.nodes[k], path.nodes[(k + 1) % n]);
                CubicBez::new(a.pos, a.out_point(), b.in_point(), b.pos)
            };
            let Some((k, t)) = (0..segments)
                .map(|k| {
                    let near = segment(k).nearest(pos, 1e-4);
                    (k, near.t, near.distance_sq)
                })
                .min_by(|a, b| a.2.total_cmp(&b.2))
                .map(|(k, t, _)| (k, t))
            else {
                return (Geometry::Bezier(path), 0);
            };
            let (a, b) = (path.nodes[k], path.nodes[(k + 1) % n]);
            let node = if a.handle_out == Vec2::ZERO && b.handle_in == Vec2::ZERO {
                BezierNode::corner(a.pos.lerp(b.pos, t))
            } else {
                let cubic = segment(k);
                let (left, right) = (cubic.subsegment(0.0..t), cubic.subsegment(t..1.0));
                path.nodes[k].handle_out = left.p1 - left.p0;
                path.nodes[(k + 1) % n].handle_in = right.p2 - right.p3;
                BezierNode {
                    pos: left.p3,
                    handle_in: left.p2 - left.p3,
                    handle_out: right.p1 - right.p0,
                    kind: NodeType::Smooth,
                }
            };
            path.nodes.insert(k + 1, node);
            (Geometry::Bezier(path), k + 1)
        }
        Geometry::BSpline(mut spline) => {
            let index = bspline_insert_index(&spline, pos);
            spline.ctrl.insert(index, pos);
            (Geometry::BSpline(spline), index)
        }
        other => (other, 0),
    }
}

/// Куда вставить контрольную точку: между соседями, обход через которых удлиняется меньше всего.
fn bspline_insert_index(spline: &BSpline, pos: Point) -> usize {
    let n = spline.ctrl.len();
    let pairs = if spline.closed { n } else { n.saturating_sub(1) };
    (0..pairs)
        .min_by(|&i, &j| {
            let cost = |k: usize| {
                let (a, b) = (spline.ctrl[k], spline.ctrl[(k + 1) % n]);
                a.distance(pos) + pos.distance(b) - a.distance(b)
            };
            cost(i).total_cmp(&cost(j))
        })
        .map_or(n, |k| k + 1)
}

/// Удаляет узлы `indices` (Безье или контрольные точки B-сплайна).
pub fn remove_nodes(geometry: &Geometry, indices: &[usize]) -> Result<Geometry, PathEditError> {
    let mut doomed = indices.to_vec();
    doomed.sort_unstable();
    doomed.dedup();
    let allowed = |items: usize, closed: bool| {
        doomed.last().is_some_and(|&i| i < items) && items - doomed.len() >= min_nodes(closed)
    };
    match geometry.clone() {
        Geometry::Bezier(mut path) if allowed(path.nodes.len(), path.closed) => {
            for &i in doomed.iter().rev() {
                path.nodes.remove(i);
            }
            Ok(Geometry::Bezier(path))
        }
        Geometry::BSpline(mut spline) if allowed(spline.ctrl.len(), spline.closed) => {
            for &i in doomed.iter().rev() {
                spline.ctrl.remove(i);
            }
            Ok(Geometry::BSpline(spline))
        }
        Geometry::Bezier(_) | Geometry::BSpline(_) => Err(PathEditError::TooFewNodes),
        // составной контур: номера сквозные по контурам; контур, где узлов не осталось
        // на фигуру, убирается целиком, но хотя бы один контур остаётся
        Geometry::Compound(paths) => {
            let mut out = Vec::new();
            let mut base = 0;
            for mut path in paths {
                let n = path.nodes.len();
                let mine: Vec<usize> =
                    doomed.iter().filter(|&&i| i >= base && i < base + n).map(|&i| i - base).collect();
                base += n;
                if n - mine.len() < min_nodes(path.closed) {
                    if mine.is_empty() {
                        out.push(path);
                    }
                    continue;
                }
                for &i in mine.iter().rev() {
                    path.nodes.remove(i);
                }
                out.push(path);
            }
            if doomed.last().is_none_or(|&i| i >= base) {
                return Err(PathEditError::NoNode);
            }
            match out.len() {
                0 => Err(PathEditError::TooFewNodes),
                1 => Ok(Geometry::Bezier(out.remove(0))),
                _ => Ok(Geometry::Compound(out)),
            }
        }
        _ => Err(PathEditError::NoNode),
    }
}

/// Узлы, по которым правится контур: точки Безье или контрольные точки B-сплайна.
#[must_use]
pub fn node_points(geometry: &Geometry) -> Vec<Point> {
    match geometry {
        Geometry::Bezier(path) => path.nodes.iter().map(|n| n.pos).collect(),
        Geometry::BSpline(spline) => spline.ctrl.clone(),
        _ => Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(points: &[(f64, f64)], closed: bool) -> Geometry {
        Geometry::Bezier(BezierPath {
            nodes: points.iter().map(|&(x, y)| BezierNode::corner(Point::new(x, y))).collect(),
            closed,
        })
    }

    fn nodes(g: &Geometry) -> Vec<(f64, f64)> {
        let Geometry::Bezier(path) = g else { panic!("контур Безье") };
        path.nodes.iter().map(|n| (n.pos.x, n.pos.y)).collect()
    }

    #[test]
    fn remove_nodes_in_compound_uses_global_indices() {
        let bez = |g: Geometry| match g {
            Geometry::Bezier(p) => p,
            _ => unreachable!(),
        };
        let outer = bez(line(&[(0.0, 0.0), (10.0, 0.0), (10.0, 10.0), (0.0, 10.0)], true));
        let hole = bez(line(&[(2.0, 2.0), (4.0, 2.0), (4.0, 4.0)], true));
        let compound = Geometry::Compound(vec![outer, hole]);
        // узел 5 — второй узел дырки; у неё остаётся 2 узла — меньше замкнутого минимума,
        // поэтому дырка уходит целиком, остаётся один контур
        let g = remove_nodes(&compound, &[5]).unwrap();
        assert_eq!(nodes(&g), [(0.0, 0.0), (10.0, 0.0), (10.0, 10.0), (0.0, 10.0)]);
        // узел 1 — из внешнего контура: оба контура остаются
        let Geometry::Compound(paths) = remove_nodes(&compound, &[1]).unwrap() else { panic!("составной") };
        assert_eq!((paths[0].nodes.len(), paths[1].nodes.len()), (3, 3));
        assert!(remove_nodes(&compound, &[99]).is_err());
    }

    #[test]
    fn split_closed_opens_at_node() {
        let square = line(&[(0.0, 0.0), (10.0, 0.0), (10.0, 10.0), (0.0, 10.0)], true);
        let Split::Opened(g) = split(&square, 2).unwrap() else { panic!("один контур") };
        assert_eq!(nodes(&g), [(10.0, 10.0), (0.0, 10.0), (0.0, 0.0), (10.0, 0.0), (10.0, 10.0)]);
        assert!(matches!(g, Geometry::Bezier(BezierPath { closed: false, .. })));
    }

    #[test]
    fn split_open_makes_two_parts_sharing_node() {
        let zig = line(&[(0.0, 0.0), (10.0, 0.0), (20.0, 5.0)], false);
        let Split::Parts(a, b) = split(&zig, 1).unwrap() else { panic!("две части") };
        assert_eq!(nodes(&a), [(0.0, 0.0), (10.0, 0.0)]);
        assert_eq!(nodes(&b), [(10.0, 0.0), (20.0, 5.0)]);
        assert_eq!(split(&zig, 0), Err(PathEditError::AtEnd));
    }

    #[test]
    fn merge_ends_closes_and_neighbours_collapse() {
        let open = line(&[(0.0, 0.0), (10.0, 0.0), (10.0, 10.0), (0.0, 2.0)], false);
        let (closed, index) = merge(&open, 3, 0).unwrap();
        assert_eq!(index, 0);
        assert_eq!(nodes(&closed), [(0.0, 1.0), (10.0, 0.0), (10.0, 10.0)]);
        assert!(matches!(closed, Geometry::Bezier(BezierPath { closed: true, .. })));
        let (g, index) = merge(&open, 1, 2).unwrap();
        assert_eq!((nodes(&g), index), (vec![(0.0, 0.0), (10.0, 5.0), (0.0, 2.0)], 1));
        assert_eq!(merge(&open, 0, 2).err(), Some(PathEditError::NotNeighbours));
        let short = line(&[(0.0, 0.0), (1.0, 0.0)], false);
        assert_eq!(merge(&short, 0, 1).err(), Some(PathEditError::TooFewNodes));
    }

    #[test]
    fn join_picks_nearest_ends_and_keeps_handles() {
        let mut a: Vec<BezierNode> = vec![BezierNode::corner(Point::new(10.0, 0.0)), BezierNode::corner(Point::ZERO)];
        a[1].handle_in = Vec2::new(3.0, 0.0);
        let b = vec![BezierNode::corner(Point::new(30.0, 0.0)), BezierNode::corner(Point::new(12.0, 0.0))];
        let joined = join_chains(a, b);
        let pos: Vec<f64> = joined.iter().map(|n| n.pos.x).collect();
        assert_eq!(pos, [0.0, 11.0, 30.0]);
        // Развёрнутый первый контур: входящая ручка стала исходящей у начала.
        assert_eq!(joined[0].handle_out, Vec2::new(3.0, 0.0));
    }
}
