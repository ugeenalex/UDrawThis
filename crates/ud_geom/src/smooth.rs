use kurbo::Point;

/// Потоковое сглаживание ввода для Free Hand Pencil.
///
/// Экспоненциальное скользящее среднее с отбрасыванием слишком близких точек.
/// `strength = 0` — без сглаживания, `1` — максимальное.
#[derive(Clone, Debug)]
pub struct StrokeSmoother {
    alpha: f64,
    min_distance: f64,
    state: Option<Point>,
    points: Vec<Point>,
}

impl StrokeSmoother {
    /// `min_distance` — в единицах документа (обычно 1 экранный пиксель / zoom).
    #[must_use]
    pub fn new(strength: f64, min_distance: f64) -> Self {
        // При strength=1 новая точка входит с весом 0.08: сильное сглаживание,
        // но штрих ещё успевает за пером.
        let alpha = 1.0 - strength.clamp(0.0, 1.0) * 0.92;
        Self { alpha, min_distance: min_distance.max(0.0), state: None, points: Vec::new() }
    }

    pub fn push(&mut self, raw: Point) {
        let smoothed = match self.state {
            None => raw,
            Some(prev) => prev.lerp(raw, self.alpha),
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
