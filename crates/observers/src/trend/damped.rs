use sysora_event_engine::Point;
use sysora_telemetry::count_as_f64;

use super::robust::{MAX_FIT_POINTS, Z_EIGHTY_PERCENT, median, whole};

const ALPHAS: [f64; 6] = [0.05, 0.1, 0.2, 0.35, 0.5, 0.8];
const TREND_RATIOS: [f64; 4] = [0.02, 0.1, 0.3, 1.0];
const DAMPINGS: [f64; 6] = [0.8, 0.9, 0.95, 0.98, 0.99, 0.995];
const MIN_CELLS: usize = 12;
const PARAMETERS: usize = 3;
pub(crate) const MAX_STEPS: usize = 50_000;

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Grid {
    pub values: Vec<f64>,
    pub step_seconds: f64,
}

pub(crate) fn regrid(points: &[Point]) -> Option<Grid> {
    let first = points.first()?;
    let last = points.last()?;
    let span = last.at.seconds_since(first.at);
    let cells = MAX_FIT_POINTS.min(points.len());
    if span <= 0.0 || cells < MIN_CELLS {
        return None;
    }
    let width = span / count_as_f64(cells);
    let mut buckets: Vec<Vec<f64>> = vec![Vec::new(); cells];
    for point in points {
        let index = whole(point.at.seconds_since(first.at) / width).min(cells - 1);
        buckets[index].push(point.value);
    }
    let known: Vec<Option<f64>> = buckets
        .iter_mut()
        .map(|bucket| if bucket.is_empty() { None } else { Some(median(bucket)) })
        .collect();
    let empty = known.iter().filter(|value| value.is_none()).count();
    if empty * 2 > cells {
        return None;
    }
    Some(Grid { values: fill(&known)?, step_seconds: width })
}

fn fill(known: &[Option<f64>]) -> Option<Vec<f64>> {
    let mut values = Vec::with_capacity(known.len());
    let mut previous: Option<(usize, f64)> = None;
    for (index, value) in known.iter().enumerate() {
        let Some(value) = *value else {
            values.push(f64::NAN);
            continue;
        };
        if let Some((before, level)) = previous {
            let gap = count_as_f64(index - before);
            for (offset, cell) in values[before + 1..index].iter_mut().enumerate() {
                let share = count_as_f64(offset + 1) / gap;
                *cell = level + (value - level) * share;
            }
        } else if index > 0 {
            return None;
        }
        values.push(value);
        previous = Some((index, value));
    }
    (previous.is_some_and(|(index, _)| index + 1 == known.len())).then_some(values)
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Damped {
    level: f64,
    trend: f64,
    alpha: f64,
    beta: f64,
    phi: f64,
    sigma: f64,
    step_seconds: f64,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct DampedReach {
    pub median: Option<f64>,
    pub earliest: Option<f64>,
    pub latest: Option<f64>,
}

pub(crate) fn fit(grid: &Grid, trend_per_second: f64) -> Option<Damped> {
    let values = &grid.values;
    if values.len() < MIN_CELLS || values.iter().any(|value| !value.is_finite()) {
        return None;
    }
    let start_trend = trend_per_second * grid.step_seconds;
    let mut best: Option<(f64, Damped)> = None;
    for &alpha in &ALPHAS {
        for &ratio in &TREND_RATIOS {
            for &phi in &DAMPINGS {
                let beta = alpha * ratio;
                let (mut level, mut trend, mut squares) = (values[0], start_trend, 0.0);
                for &value in &values[1..] {
                    let predicted = level + phi * trend;
                    let error = value - predicted;
                    squares += error * error;
                    level = predicted + alpha * error;
                    trend = phi * trend + beta * error;
                }
                let candidate = Damped {
                    level,
                    trend,
                    alpha,
                    beta,
                    phi,
                    sigma: 0.0,
                    step_seconds: grid.step_seconds,
                };
                let better = best.is_none_or(|(least, _)| squares < least);
                if squares.is_finite() && better {
                    best = Some((squares, candidate));
                }
            }
        }
    }
    let (squares, mut model) = best?;
    let degrees = (values.len() - 1).saturating_sub(PARAMETERS).max(1);
    model.sigma = (squares / count_as_f64(degrees)).sqrt();
    (model.level.is_finite() && model.trend.is_finite() && model.sigma.is_finite()).then_some(model)
}

impl Damped {
    pub(crate) fn step_seconds(&self) -> f64 {
        self.step_seconds
    }

    pub(crate) fn sigma(&self) -> f64 {
        self.sigma
    }

    fn gain(&self, steps: f64) -> f64 {
        self.phi * (1.0 - self.phi.powf(steps)) / (1.0 - self.phi)
    }

    pub(crate) fn mean(&self, steps: f64) -> f64 {
        self.level + self.trend * self.gain(steps)
    }

    pub(crate) fn asymptote(&self) -> f64 {
        self.level + self.trend * self.phi / (1.0 - self.phi)
    }

    pub(crate) fn trend_per_second(&self) -> f64 {
        self.trend / self.step_seconds
    }

    #[must_use]
    pub(crate) fn moved(&self, steps: f64) -> Self {
        Self { level: self.mean(steps), trend: self.trend * self.phi.powf(steps), ..*self }
    }

    fn innovation(&self, lead: usize) -> f64 {
        let reach = self.phi * (1.0 - self.phi.powi(i32::try_from(lead).unwrap_or(i32::MAX)))
            / (1.0 - self.phi);
        self.alpha + self.beta * reach
    }

    pub(crate) fn spread(&self, steps: usize) -> f64 {
        let accumulated: f64 = (1..steps).map(|lead| self.innovation(lead).powi(2)).sum();
        self.sigma * (1.0 + accumulated).sqrt()
    }

    pub(crate) fn reach(&self, limit: f64, toward: f64, scan_steps: usize) -> DampedReach {
        let gap = (limit - self.level) * toward;
        if gap <= 0.0 {
            return DampedReach { median: Some(0.0), earliest: Some(0.0), latest: Some(0.0) };
        }
        let drift = self.trend * toward;
        let median_at = if drift > 0.0 {
            let share = gap * (1.0 - self.phi) / (drift * self.phi);
            (share < 1.0).then(|| (1.0 - share).ln() / self.phi.ln())
        } else {
            None
        };
        let (mut earliest_at, mut latest_at) = (None, None);
        let mut accumulated = 0.0;
        for steps in 1..=scan_steps.min(MAX_STEPS) {
            if steps >= 2 {
                accumulated += self.innovation(steps - 1).powi(2);
            }
            let margin = Z_EIGHTY_PERCENT * self.sigma * (1.0 + accumulated).sqrt();
            let mean = self.mean(count_as_f64(steps));
            if earliest_at.is_none() && (mean + toward * margin - limit) * toward >= 0.0 {
                earliest_at = Some(count_as_f64(steps));
            }
            if (mean - toward * margin - limit) * toward >= 0.0 {
                latest_at = Some(count_as_f64(steps));
                break;
            }
        }
        DampedReach { median: median_at, earliest: earliest_at, latest: latest_at }
    }
}

#[cfg(test)]
mod tests {
    use sysora_event_engine::Point;
    use sysora_telemetry::Timestamp;

    use super::{fit, regrid};

    fn point(seconds: u32, value: f64) -> Point {
        Point { at: Timestamp::from_unix_millis(u64::from(seconds) * 1_000), value }
    }

    fn saturating(count: u32, step: u32, ceiling: f64, rate: f64) -> Vec<Point> {
        (0..count)
            .map(|index| {
                let seconds = f64::from(index * step);
                point(index * step, ceiling * (1.0 - (-rate * seconds).exp()))
            })
            .collect()
    }

    #[test]
    fn a_regular_series_is_regridded_to_its_own_values_and_step() {
        let points: Vec<Point> =
            (0..40_u32).map(|index| point(index * 60, f64::from(index))).collect();
        let grid = regrid(&points).unwrap();
        assert_eq!(grid.values.len(), 40);
        assert!((grid.step_seconds - 39.0 * 60.0 / 40.0).abs() < 1e-9);
        assert!(grid.values.windows(2).all(|pair| pair[1] > pair[0]));
    }

    #[test]
    fn empty_cells_are_filled_by_a_straight_line_between_their_neighbours() {
        let mut points: Vec<Point> =
            (0..40_u32).map(|index| point(index * 60, f64::from(index) * 2.0)).collect();
        points.drain(10..13);
        let grid = regrid(&points).unwrap();
        assert!(grid.values.iter().all(|value| value.is_finite()));
        assert!(grid.values.windows(2).all(|pair| pair[1] >= pair[0] - 1e-9));
    }

    #[test]
    fn a_series_that_is_mostly_holes_has_no_grid() {
        let mut points: Vec<Point> = (0..13_u32).map(|index| point(index * 10, 1.0)).collect();
        points.push(point(100_000, 2.0));
        assert_eq!(regrid(&points), None);
        assert_eq!(regrid(&[]), None);
        let same: Vec<Point> = (0..20_u32).map(|_| point(5, 1.0)).collect();
        assert_eq!(regrid(&same), None);
    }

    #[test]
    fn a_saturating_series_has_an_asymptote_near_its_ceiling() {
        let points = saturating(200, 60, 100.0, 0.0003);
        let grid = regrid(&points).unwrap();
        let slope = (grid.values[11] - grid.values[0]) / (11.0 * grid.step_seconds);
        let model = fit(&grid, slope).unwrap();
        let asymptote = model.asymptote();
        assert!((asymptote - 100.0).abs() < 8.0, "asymptote was {asymptote}");
    }

    #[test]
    fn a_limit_above_the_asymptote_is_never_reached_and_one_below_it_is() {
        let points = saturating(200, 60, 100.0, 0.0003);
        let grid = regrid(&points).unwrap();
        let slope = (grid.values[11] - grid.values[0]) / (11.0 * grid.step_seconds);
        let model = fit(&grid, slope).unwrap().moved(0.5);
        let never = model.reach(150.0, 1.0, 10_000);
        assert_eq!(never.median, None);
        let reached = model.reach(model.asymptote() - 0.5, 1.0, 10_000);
        assert!(reached.median.is_some_and(|steps| steps > 0.0));
    }

    #[test]
    fn the_closed_form_median_agrees_with_the_mean_path() {
        let points = saturating(200, 60, 100.0, 0.0003);
        let grid = regrid(&points).unwrap();
        let slope = (grid.values[11] - grid.values[0]) / (11.0 * grid.step_seconds);
        let model = fit(&grid, slope).unwrap();
        let limit = model.mean(0.0) + 0.5 * (model.asymptote() - model.mean(0.0));
        let steps = model.reach(limit, 1.0, 1_000).median.unwrap();
        assert!((model.mean(steps) - limit).abs() < 1e-6, "{} vs {limit}", model.mean(steps));
    }

    #[test]
    fn the_spread_grows_with_the_lead_and_the_range_brackets_the_median() {
        let points: Vec<Point> = (0..120_u32)
            .map(|index| {
                let wobble = f64::from(index % 5) * 0.4;
                point(index * 60, 50.0 + 0.01 * f64::from(index * 60) + wobble)
            })
            .collect();
        let grid = regrid(&points).unwrap();
        let model = fit(&grid, 0.01).unwrap();
        assert!(model.spread(1) < model.spread(10));
        assert!(model.spread(10) < model.spread(100));
        let reach = model.reach(model.mean(500.0), 1.0, 2_000);
        let (early, median, late) = (reach.earliest.unwrap(), reach.median.unwrap(), reach.latest);
        assert!(early <= median);
        assert!(late.is_none_or(|late| late >= median));
    }

    #[test]
    fn a_limit_that_is_already_passed_is_reached_now() {
        let points = saturating(100, 60, 100.0, 0.0003);
        let grid = regrid(&points).unwrap();
        let model = fit(&grid, 0.01).unwrap();
        let reach = model.reach(50.0, 1.0, 100);
        assert_eq!(reach.median, Some(0.0));
    }

    #[test]
    fn non_finite_values_have_no_fit() {
        let points = saturating(40, 60, 10.0, 0.001);
        let mut grid = regrid(&points).unwrap();
        grid.values[3] = f64::NAN;
        assert_eq!(fit(&grid, 0.0), None);
    }
}
