use kurbo::Point;

/// Длина «поводка» при максимальном сглаживании, экранные пиксели.
const MAX_STRING_PX: f64 = 18.0;

/// Потоковое сглаживание ввода для Free Hand Pencil.
///
/// Два шага: «поводок» (lazy brush) — линия идёт за пером на нитке и не
/// повторяет дрожь короче нитки, — и экспоненциальное скользящее среднее.
/// Слишком близкие точки отбрасываются. `strength = 0` — без сглаживания,
/// `1` — максимальное.
#[derive(Clone, Debug)]
pub struct StrokeSmoother {
    alpha: f64,
    /// Длина поводка в единицах документа.
    string: f64,
    /// Конец поводка: точка, которую тянет перо.
    lead: Option<Point>,
    min_distance: f64,
    state: Option<Point>,
    points: Vec<Point>,
}

impl StrokeSmoother {
    /// `px` — один экранный пиксель в единицах документа (1 / zoom): ближе него
    /// точки отбрасываются, от него считается длина поводка.
    #[must_use]
    pub fn new(strength: f64, px: f64) -> Self {
        let strength = strength.clamp(0.0, 1.0);
        let px = px.max(0.0);
        // При strength=1 новая точка входит с весом 0.15: сглаживание сильное,
        // а поводок уже убрал дрожь, так что штрих успевает за пером.
        let alpha = 1.0 - strength * 0.85;
        let string = strength * strength * MAX_STRING_PX * px;
        Self { alpha, string, lead: None, min_distance: px, state: None, points: Vec::new() }
    }

    pub fn push(&mut self, raw: Point) {
        // Поводок: конец двигается, только когда перо отходит дальше длины нитки.
        let lead = match self.lead {
            None => raw,
            Some(lead) => {
                let d = raw.distance(lead);
                if d > self.string { raw.lerp(lead, self.string / d) } else { lead }
            }
        };
        self.lead = Some(lead);
        let smoothed = match self.state {
            None => lead,
            Some(prev) => prev.lerp(lead, self.alpha),
        };
        self.state = Some(smoothed);
        self.append(smoothed);
    }

    /// Завершает штрих: догоняет последнюю сырую точку, чтобы конец
    /// линии не отставал от пера.
    pub fn finish(&mut self, last_raw: Point) {
        let Some(mut current) = self.state else {
            self.append(last_raw);
            return;
        };
        for _ in 0..8 {
            current = current.lerp(last_raw, 0.5);
            self.append(current);
        }
        // Конец штриха всегда точно в последней точке пера.
        match self.points.last_mut() {
            Some(last) if last.distance(last_raw) < self.min_distance => *last = last_raw,
            _ => self.points.push(last_raw),
        }
        self.state = Some(last_raw);
    }

    fn append(&mut self, p: Point) {
        if self.points.last().is_none_or(|last| last.distance(p) >= self.min_distance) {
            self.points.push(p);
        }
    }

    #[must_use]
    pub fn points(&self) -> &[Point] {
        &self.points
    }

    #[must_use]
    pub fn into_points(self) -> Vec<Point> {
        self.points
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn zero_strength_passes_points_through() {
        let mut s = StrokeSmoother::new(0.0, 0.0);
        let input = [Point::new(0.0, 0.0), Point::new(5.0, 1.0), Point::new(9.0, -3.0)];
        input.iter().for_each(|&p| s.push(p));
        assert_eq!(s.points(), &input);
    }

    #[test]
    fn strong_smoothing_removes_jitter() {
        let mut s = StrokeSmoother::new(1.0, 1.0);
        // Дрожь ±3 px поперёк прямой — короче поводка в 18 px.
        for i in 0..200 {
            let y = if i % 2 == 0 { 3.0 } else { -3.0 };
            s.push(Point::new(f64::from(i), y));
        }
        let max_y = s.points().iter().skip(30).map(|p| p.y.abs()).fold(0.0, f64::max);
        assert!(max_y < 1.0, "дрожь осталась: {max_y}");
    }

    #[test]
    fn finish_reaches_last_point_and_drops_duplicates() {
        let mut s = StrokeSmoother::new(1.0, 0.5);
        for i in 0..20 {
            s.push(Point::new(f64::from(i), 0.0));
        }
        s.finish(Point::new(19.0, 0.0));
        assert_eq!(*s.points().last().unwrap(), Point::new(19.0, 0.0));
        assert!(s.points().windows(2).all(|w| w[0].distance(w[1]) >= 0.5));
    }
}
