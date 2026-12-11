use sysora_telemetry::count_as_f64;

use crate::Point;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Window {
    points: Vec<Point>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Trend {
    pub slope_per_second: f64,
    pub value_now: f64,
    pub r_squared: f64,
    pub points: usize,
}

impl Trend {
    pub fn seconds_until(&self, target: f64) -> Option<f64> {
        if !self.slope_per_second.is_normal() {
            return None;
        }
        let seconds = (target - self.value_now) / self.slope_per_second;
        (seconds >= 0.0).then_some(seconds)
    }
}

impl Window {
    pub fn new(points: Vec<Point>) -> Self {
        Self { points }
    }

    pub fn points(&self) -> &[Point] {
        &self.points
    }

    pub fn len(&self) -> usize {
        self.points.len()
    }

    pub fn is_empty(&self) -> bool {
        self.points.is_empty()
    }

    pub fn first(&self) -> Option<Point> {
        self.points.first().copied()
    }

    pub fn last(&self) -> Option<Point> {
        self.points.last().copied()
    }

    pub fn values(&self) -> impl Iterator<Item = f64> + '_ {
        self.points.iter().map(|point| point.value)
    }

    pub fn mean(&self) -> Option<f64> {
        if self.is_empty() {
            return None;
        }
        Some(self.values().sum::<f64>() / count_as_f64(self.len()))
    }

    pub fn variance(&self) -> Option<f64> {
        if self.len() < 2 {
            return None;
        }
        let mean = self.mean()?;
        let squares: f64 = self.values().map(|value| (value - mean).powi(2)).sum();
        Some(squares / count_as_f64(self.len() - 1))
    }

    pub fn std_dev(&self) -> Option<f64> {
        self.variance().map(f64::sqrt)
    }

    pub fn min(&self) -> Option<f64> {
        self.values().reduce(f64::min)
    }

    pub fn max(&self) -> Option<f64> {
        self.values().reduce(f64::max)
    }

    pub fn median(&self) -> Option<f64> {
        median_of(self.values().collect())
    }

    pub fn mad(&self) -> Option<f64> {
        let median = self.median()?;
        median_of(self.values().map(|value| (value - median).abs()).collect())
    }

    pub fn trend(&self) -> Option<Trend> {
        if self.len() < 2 {
            return None;
        }
        let last_at = self.last()?.at;
        let xs: Vec<f64> =
            self.points.iter().map(|point| -last_at.seconds_since(point.at)).collect();
        let mean_x = xs.iter().sum::<f64>() / count_as_f64(xs.len());
        let mean_y = self.mean()?;
        let sxx: f64 = xs.iter().map(|x| (x - mean_x).powi(2)).sum();
        if sxx <= f64::EPSILON {
            return None;
        }
        let sxy: f64 = xs.iter().zip(self.values()).map(|(x, y)| (x - mean_x) * (y - mean_y)).sum();
        let slope = sxy / sxx;
        let intercept = mean_y - slope * mean_x;
        let total: f64 = self.values().map(|y| (y - mean_y).powi(2)).sum();
        let residual: f64 =
            xs.iter().zip(self.values()).map(|(x, y)| (y - (intercept + slope * x)).powi(2)).sum();
        let r_squared =
            if total <= f64::EPSILON { 1.0 } else { (1.0 - residual / total).clamp(0.0, 1.0) };
        Some(Trend { slope_per_second: slope, value_now: intercept, r_squared, points: self.len() })
    }
}

fn median_of(mut values: Vec<f64>) -> Option<f64> {
    if values.is_empty() {
        return None;
    }
    values.sort_by(f64::total_cmp);
    let middle = values.len() / 2;
    if values.len() % 2 == 1 {
        values.get(middle).copied()
    } else {
        let below = values.get(middle - 1)?;
        let above = values.get(middle)?;
        Some(f64::midpoint(*below, *above))
    }
}

#[cfg(test)]
mod tests {
    use sysora_telemetry::Timestamp;

    use super::Window;
    use crate::Point;

    fn window(values: &[f64]) -> Window {
        let points = values
            .iter()
            .enumerate()
            .map(|(index, value)| Point {
                at: Timestamp::from_unix_millis(u64::try_from(index).unwrap() * 10_000),
                value: *value,
            })
            .collect();
        Window::new(points)
    }

    fn close(left: f64, right: f64) -> bool {
        (left - right).abs() < 1e-9
    }

    #[test]
    fn an_empty_window_has_no_statistics() {
        let window = Window::default();
        assert!(window.mean().is_none());
        assert!(window.variance().is_none());
        assert!(window.min().is_none());
        assert!(window.median().is_none());
        assert!(window.mad().is_none());
        assert!(window.trend().is_none());
    }

    #[test]
    fn computes_mean_min_and_max() {
        let window = window(&[2.0, 4.0, 6.0, 8.0]);
        assert!(close(window.mean().unwrap(), 5.0));
        assert!(close(window.min().unwrap(), 2.0));
        assert!(close(window.max().unwrap(), 8.0));
    }

    #[test]
    fn variance_uses_the_sample_estimator() {
        let window = window(&[2.0, 4.0, 4.0, 4.0, 5.0, 5.0, 7.0, 9.0]);
        assert!(close(window.variance().unwrap(), 32.0 / 7.0));
        assert!(close(window.std_dev().unwrap(), (32.0_f64 / 7.0).sqrt()));
    }

    #[test]
    fn a_single_point_has_no_variance() {
        assert!(window(&[3.0]).variance().is_none());
    }

    #[test]
    fn median_handles_odd_and_even_lengths() {
        assert!(close(window(&[9.0, 1.0, 5.0]).median().unwrap(), 5.0));
        assert!(close(window(&[1.0, 2.0, 3.0, 10.0]).median().unwrap(), 2.5));
    }

    #[test]
    fn mad_ignores_a_single_outlier() {
        let window = window(&[10.0, 11.0, 12.0, 11.0, 10.0, 500.0]);
        assert!(close(window.median().unwrap(), 11.0));
        assert!(close(window.mad().unwrap(), 1.0));
    }

    #[test]
    fn trend_recovers_an_exact_line() {
        let window = window(&[100.0, 90.0, 80.0, 70.0, 60.0]);
        let trend = window.trend().unwrap();
        assert!(close(trend.slope_per_second, -1.0));
        assert!(close(trend.value_now, 60.0));
        assert!(close(trend.r_squared, 1.0));
        assert_eq!(trend.points, 5);
    }

    #[test]
    fn trend_projects_the_time_to_a_target() {
        let trend = window(&[100.0, 90.0, 80.0, 70.0, 60.0]).trend().unwrap();
        assert!(close(trend.seconds_until(0.0).unwrap(), 60.0));
    }

    #[test]
    fn trend_does_not_reach_a_target_it_moves_away_from() {
        let trend = window(&[10.0, 20.0, 30.0]).trend().unwrap();
        assert!(trend.seconds_until(0.0).is_none());
    }

    #[test]
    fn a_flat_series_never_reaches_any_target() {
        let trend = window(&[5.0, 5.0, 5.0, 5.0]).trend().unwrap();
        assert!(close(trend.r_squared, 1.0));
        assert!(trend.seconds_until(0.0).is_none());
    }

    #[test]
    fn noise_lowers_the_goodness_of_fit() {
        let trend = window(&[10.0, 50.0, 12.0, 48.0, 11.0, 49.0]).trend().unwrap();
        assert!(trend.r_squared < 0.2);
    }

    #[test]
    fn points_at_the_same_instant_have_no_trend() {
        let at = Timestamp::from_unix_millis(1_000);
        let window = Window::new(vec![Point { at, value: 1.0 }, Point { at, value: 2.0 }]);
        assert!(window.trend().is_none());
    }
}
