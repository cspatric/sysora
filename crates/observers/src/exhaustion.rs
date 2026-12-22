use std::time::Duration;

use serde::{Deserialize, Serialize};
use sysora_event_engine::{Point, Window};
use sysora_telemetry::count_as_f64;

const MAX_FIT_POINTS: usize = 128;
const MIN_SLOPES: usize = 3;
const Z_EIGHTY_PERCENT: f64 = 1.281_551_565_5;
const MAX_AUTOCORRELATION: f64 = 0.95;

#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Estimator {
    #[default]
    LeastSquares,
    Robust,
}

impl Estimator {
    pub const ALL: [Self; 2] = [Self::LeastSquares, Self::Robust];

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::LeastSquares => "least_squares",
            Self::Robust => "robust",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Calibration {
    Uncalibrated,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Requirements {
    pub min_points: usize,
    pub min_span: Duration,
    pub min_r_squared: f64,
}

impl Default for Requirements {
    fn default() -> Self {
        Self { min_points: 30, min_span: Duration::ZERO, min_r_squared: 0.8 }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Shortfall {
    pub points: usize,
    pub needed_points: usize,
    pub span_seconds: f64,
    pub needed_span_seconds: f64,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Interval {
    pub earliest_seconds: f64,
    pub latest_seconds: f64,
    pub calibration: Calibration,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Estimate {
    pub seconds: f64,
    pub slope_per_second: f64,
    pub value_now: f64,
    pub points: usize,
    pub span_seconds: f64,
    pub r_squared: Option<f64>,
    pub interval: Option<Interval>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Projection {
    Insufficient(Shortfall),
    Unavailable,
    Unclear,
    Receding,
    Approaching(Estimate),
}

impl Projection {
    pub fn seconds(&self) -> Option<f64> {
        match self {
            Self::Approaching(estimate) => Some(estimate.seconds),
            Self::Insufficient(_) | Self::Unavailable | Self::Unclear | Self::Receding => None,
        }
    }
}

pub fn project(
    window: &Window,
    limit: f64,
    estimator: Estimator,
    requirements: &Requirements,
) -> Projection {
    let span = span_seconds(window.points());
    let needed_span = requirements.min_span.as_secs_f64();
    if window.len() < requirements.min_points || span < needed_span {
        return Projection::Insufficient(Shortfall {
            points: window.len(),
            needed_points: requirements.min_points,
            span_seconds: span,
            needed_span_seconds: needed_span,
        });
    }
    match estimator {
        Estimator::LeastSquares => least_squares(window, limit, requirements.min_r_squared, span),
        Estimator::Robust => robust(window.points(), limit, span),
    }
}

fn span_seconds(points: &[Point]) -> f64 {
    match (points.first(), points.last()) {
        (Some(first), Some(last)) => last.at.seconds_since(first.at),
        _ => 0.0,
    }
}

fn least_squares(window: &Window, limit: f64, minimum_fit: f64, span: f64) -> Projection {
    let Some(trend) = window.trend() else { return Projection::Unavailable };
    if trend.r_squared < minimum_fit {
        return Projection::Unclear;
    }
    let Some(seconds) = trend.seconds_until(limit) else { return Projection::Receding };
    Projection::Approaching(Estimate {
        seconds,
        slope_per_second: trend.slope_per_second,
        value_now: trend.value_now,
        points: window.len(),
        span_seconds: span,
        r_squared: Some(trend.r_squared),
        interval: None,
    })
}

struct Thinned {
    seconds: Vec<f64>,
    values: Vec<f64>,
}

fn median(values: &mut [f64]) -> f64 {
    values.sort_by(f64::total_cmp);
    let middle = values.len() / 2;
    if values.len() % 2 == 1 {
        values[middle]
    } else {
        f64::midpoint(values[middle - 1], values[middle])
    }
}

fn thin(points: &[Point]) -> Thinned {
    let Some(last) = points.last() else {
        return Thinned { seconds: Vec::new(), values: Vec::new() };
    };
    let offset = |point: &Point| -last.at.seconds_since(point.at);
    if points.len() <= MAX_FIT_POINTS {
        return Thinned {
            seconds: points.iter().map(offset).collect(),
            values: points.iter().map(|point| point.value).collect(),
        };
    }
    let mut thinned = Thinned { seconds: Vec::new(), values: Vec::new() };
    for bucket in 0..MAX_FIT_POINTS {
        let from = bucket * points.len() / MAX_FIT_POINTS;
        let to = (bucket + 1) * points.len() / MAX_FIT_POINTS;
        let slice = &points[from..to];
        let mut values: Vec<f64> = slice.iter().map(|point| point.value).collect();
        thinned.seconds.push(slice.iter().map(offset).sum::<f64>() / count_as_f64(slice.len()));
        thinned.values.push(median(&mut values));
    }
    thinned
}

fn lag_one_autocorrelation(residuals: &[f64]) -> f64 {
    if residuals.len() < 3 {
        return 0.0;
    }
    let mean = residuals.iter().sum::<f64>() / count_as_f64(residuals.len());
    let variance: f64 = residuals.iter().map(|value| (value - mean).powi(2)).sum();
    if variance <= f64::EPSILON {
        return 0.0;
    }
    let covariance: f64 =
        residuals.windows(2).map(|pair| (pair[0] - mean) * (pair[1] - mean)).sum();
    (covariance / variance).clamp(0.0, MAX_AUTOCORRELATION)
}

#[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
fn whole(value: f64) -> usize {
    value.max(0.0) as usize
}

struct Line {
    slope: f64,
    level_now: f64,
    slope_low: f64,
    slope_high: f64,
}

fn theil_sen(thinned: &Thinned) -> Option<Line> {
    let count = thinned.values.len();
    let mut slopes = Vec::with_capacity(count * count.saturating_sub(1) / 2);
    for earlier in 0..count {
        for later in earlier + 1..count {
            let elapsed = thinned.seconds[later] - thinned.seconds[earlier];
            if elapsed > 0.0 {
                slopes.push((thinned.values[later] - thinned.values[earlier]) / elapsed);
            }
        }
    }
    if slopes.len() < MIN_SLOPES {
        return None;
    }
    slopes.sort_by(f64::total_cmp);
    let pairs = slopes.len();
    let slope = if pairs % 2 == 1 {
        slopes[pairs / 2]
    } else {
        f64::midpoint(slopes[pairs / 2 - 1], slopes[pairs / 2])
    };
    let mut intercepts: Vec<f64> = thinned
        .values
        .iter()
        .zip(&thinned.seconds)
        .map(|(value, seconds)| value - slope * seconds)
        .collect();
    let level_now = median(&mut intercepts);
    let residuals: Vec<f64> = intercepts.iter().map(|intercept| intercept - level_now).collect();
    let rho = lag_one_autocorrelation(&residuals);
    let inflation = ((1.0 + rho) / (1.0 - rho)).sqrt();
    let n = count_as_f64(count);
    let spread = Z_EIGHTY_PERCENT * (n * (n - 1.0) * (2.0 * n + 5.0) / 18.0).sqrt() * inflation;
    let total = count_as_f64(pairs);
    let low = whole((total - spread) / 2.0).saturating_sub(1);
    let high = whole(f64::midpoint(total, spread).ceil()).min(pairs - 1);
    Some(Line { slope, level_now, slope_low: slopes[low], slope_high: slopes[high] })
}

fn robust(points: &[Point], limit: f64, span: f64) -> Projection {
    if !limit.is_finite() || points.iter().any(|point| !point.value.is_finite()) {
        return Projection::Unavailable;
    }
    let Some(line) = theil_sen(&thin(points)) else { return Projection::Unavailable };
    let gap = limit - line.level_now;
    let toward = if gap < 0.0 { -1.0 } else { 1.0 };
    let pace = line.slope * toward;
    if !pace.is_normal() || pace < 0.0 {
        return Projection::Receding;
    }
    let quickest = (line.slope_low * toward).max(line.slope_high * toward);
    let slowest = (line.slope_low * toward).min(line.slope_high * toward);
    if slowest <= 0.0 {
        return Projection::Unclear;
    }
    let distance = gap.abs();
    let seconds = distance / pace;
    Projection::Approaching(Estimate {
        seconds,
        slope_per_second: line.slope,
        value_now: line.level_now,
        points: points.len(),
        span_seconds: span,
        r_squared: None,
        interval: Some(Interval {
            earliest_seconds: (distance / quickest).min(seconds),
            latest_seconds: (distance / slowest).max(seconds),
            calibration: Calibration::Uncalibrated,
        }),
    })
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use sysora_event_engine::{Point, Window};
    use sysora_telemetry::Timestamp;

    use super::{Calibration, Estimate, Estimator, Projection, Requirements, project};

    fn point(seconds: u32, value: f64) -> Point {
        Point { at: Timestamp::from_unix_millis(u64::from(seconds) * 1_000), value }
    }

    fn line(count: u32, step: u32, start: f64, slope: f64) -> Window {
        Window::new(
            (0..count)
                .map(|index| point(index * step, start + slope * f64::from(index * step)))
                .collect(),
        )
    }

    fn needs(points: usize, minutes: u64) -> Requirements {
        Requirements {
            min_points: points,
            min_span: Duration::from_secs(minutes * 60),
            min_r_squared: 0.8,
        }
    }

    fn estimate(projection: Projection) -> Estimate {
        match projection {
            Projection::Approaching(estimate) => estimate,
            other => panic!("expected an estimate, got {other:?}"),
        }
    }

    #[test]
    fn both_estimators_recover_the_time_to_the_limit_on_a_clean_line() {
        let window = line(120, 60, 100.0, 0.5);
        let latest = 100.0 + 0.5 * 119.0 * 60.0;
        let expected = (10_000.0 - latest) / 0.5;
        for estimator in Estimator::ALL {
            let found = estimate(project(&window, 10_000.0, estimator, &needs(30, 30)));
            assert!((found.seconds - expected).abs() / expected < 0.01, "{estimator:?}");
            assert_eq!(found.points, 120);
            assert!((found.span_seconds - 119.0 * 60.0).abs() < 1e-6);
        }
    }

    #[test]
    fn a_falling_series_reaches_a_limit_below_it() {
        let window = line(120, 60, 9_000.0, -0.5);
        let found = estimate(project(&window, 0.0, Estimator::Robust, &needs(30, 30)));
        let latest = 9_000.0 - 0.5 * 119.0 * 60.0;
        assert!((found.seconds - latest / 0.5).abs() / (latest / 0.5) < 0.01);
    }

    #[test]
    fn short_history_is_an_explicit_state_that_says_what_is_missing() {
        let few = line(10, 60, 0.0, 1.0);
        let Projection::Insufficient(shortfall) =
            project(&few, 1_000.0, Estimator::Robust, &needs(30, 30))
        else {
            panic!("expected Insufficient");
        };
        assert_eq!(shortfall.points, 10);
        assert_eq!(shortfall.needed_points, 30);
        assert!((shortfall.span_seconds - 540.0).abs() < 1e-9);
        assert!((shortfall.needed_span_seconds - 1_800.0).abs() < 1e-9);
        let many_but_short = line(40, 10, 0.0, 1.0);
        for estimator in Estimator::ALL {
            assert!(matches!(
                project(&many_but_short, 1e6, estimator, &needs(30, 30)),
                Projection::Insufficient(_)
            ));
        }
        assert!(matches!(
            project(&Window::default(), 1.0, Estimator::Robust, &needs(1, 0)),
            Projection::Insufficient(_)
        ));
    }

    #[test]
    fn a_trend_that_moves_away_from_the_limit_is_receding() {
        let window = line(120, 60, 5_000.0, -1.0);
        for estimator in Estimator::ALL {
            assert_eq!(
                project(&window, 10_000.0, estimator, &needs(30, 30)),
                Projection::Receding,
                "{estimator:?}"
            );
        }
    }

    #[test]
    fn a_flat_series_never_exhausts() {
        let window = line(120, 60, 5_000.0, 0.0);
        assert_eq!(
            project(&window, 10_000.0, Estimator::Robust, &needs(30, 30)),
            Projection::Receding
        );
    }

    #[test]
    fn the_least_squares_estimator_keeps_the_fit_gate_of_the_first_forecast() {
        let alternating: Vec<Point> = (0..120_u32)
            .map(|index| point(index * 60, if index % 2 == 0 { 0.0 } else { 1_000.0 }))
            .collect();
        assert_eq!(
            project(&Window::new(alternating), 1e9, Estimator::LeastSquares, &needs(30, 30)),
            Projection::Unclear
        );
    }

    #[test]
    fn the_least_squares_estimator_reports_what_the_window_trend_reports() {
        let window = line(90, 10, 3_000.0, -1.0);
        let trend = window.trend().unwrap();
        let found = estimate(project(&window, 0.0, Estimator::LeastSquares, &needs(30, 0)));
        assert!((found.seconds - trend.seconds_until(0.0).unwrap()).abs() < 1e-9);
        assert!((found.slope_per_second - trend.slope_per_second).abs() < 1e-12);
        assert!((found.value_now - trend.value_now).abs() < 1e-9);
        assert_eq!(found.r_squared, Some(trend.r_squared));
        assert_eq!(found.interval, None);
    }

    #[test]
    fn the_robust_estimate_ignores_a_burst_that_pulls_the_least_squares_line() {
        let mut points: Vec<Point> = (0..120_u32)
            .map(|index| point(index * 60, 100.0 + 0.1 * f64::from(index * 60)))
            .collect();
        for burst in points.iter_mut().skip(100).take(3) {
            burst.value += 5_000.0;
        }
        let window = Window::new(points);
        let robust = estimate(project(&window, 100_000.0, Estimator::Robust, &needs(30, 30)));
        assert!((robust.slope_per_second - 0.1).abs() < 0.01, "{}", robust.slope_per_second);
        let any_fit = Requirements { min_r_squared: 0.0, ..needs(30, 30) };
        let squares = estimate(project(&window, 100_000.0, Estimator::LeastSquares, &any_fit));
        assert!((squares.slope_per_second - 0.1).abs() > 0.05, "{}", squares.slope_per_second);
    }

    #[test]
    fn the_robust_interval_contains_the_estimate_and_is_never_called_calibrated() {
        let points: Vec<Point> = (0..240_u32)
            .map(|index| {
                let wobble = f64::from(index % 7) * 3.0;
                point(index * 60, 100.0 + 0.5 * f64::from(index * 60) + wobble)
            })
            .collect();
        let window = Window::new(points);
        let found = estimate(project(&window, 100_000.0, Estimator::Robust, &needs(30, 30)));
        let interval = found.interval.unwrap();
        assert!(interval.earliest_seconds <= found.seconds);
        assert!(interval.latest_seconds >= found.seconds);
        assert!(interval.earliest_seconds > 0.0 && interval.latest_seconds.is_finite());
        assert_eq!(interval.calibration, Calibration::Uncalibrated);
        assert_eq!(found.r_squared, None);
    }

    #[test]
    fn a_slope_range_that_includes_zero_is_not_a_trend() {
        let points: Vec<Point> = (0..60_u32)
            .map(|index| {
                let noise = [40.0, -40.0, 0.0][usize::try_from(index % 3).unwrap()];
                point(index * 60, 1_000.0 + 0.01 * f64::from(index * 60) + noise)
            })
            .collect();
        assert_eq!(
            project(&Window::new(points), 100_000.0, Estimator::Robust, &needs(30, 30)),
            Projection::Unclear
        );
    }

    #[test]
    fn a_noisy_series_with_a_clear_slope_still_gets_a_range() {
        let points: Vec<Point> = (0..120_u32)
            .map(|index| {
                let noise = [40.0, -40.0, 0.0][usize::try_from(index % 3).unwrap()];
                point(index * 60, 1_000.0 + 1.0 * f64::from(index * 60) + noise)
            })
            .collect();
        let found =
            estimate(project(&Window::new(points), 100_000.0, Estimator::Robust, &needs(30, 30)));
        let interval = found.interval.unwrap();
        assert!(
            interval.earliest_seconds < found.seconds && found.seconds < interval.latest_seconds
        );
    }

    #[test]
    fn exactly_the_required_points_and_span_are_enough() {
        let window = line(30, 60, 0.0, 1.0);
        assert_eq!(window.len(), 30);
        let needed = Requirements {
            min_points: 30,
            min_span: Duration::from_secs(29 * 60),
            min_r_squared: 1.0,
        };
        for estimator in Estimator::ALL {
            assert!(
                matches!(
                    project(&window, 100_000.0, estimator, &needed),
                    Projection::Approaching(_)
                ),
                "{estimator:?}"
            );
            let one_more_point = Requirements { min_points: 31, ..needed };
            assert!(matches!(
                project(&window, 100_000.0, estimator, &one_more_point),
                Projection::Insufficient(_)
            ));
            let one_more_second =
                Requirements { min_span: Duration::from_secs(29 * 60 + 1), ..needed };
            assert!(matches!(
                project(&window, 100_000.0, estimator, &one_more_second),
                Projection::Insufficient(_)
            ));
        }
    }

    #[test]
    fn correlated_residuals_widen_the_range_that_independent_ones_would_give() {
        let slope = 0.5;
        let build = |wobble: &dyn Fn(u32) -> f64| {
            Window::new(
                (0..120_u32)
                    .map(|index| {
                        point(index * 60, 100.0 + slope * f64::from(index * 60) + wobble(index))
                    })
                    .collect(),
            )
        };
        let independent = |index: u32| {
            let pattern = [1.0, -1.0, -1.0, 1.0, 1.0, 1.0, -1.0, 1.0, -1.0, -1.0];
            50.0 * pattern[usize::try_from(index % 10).unwrap()]
        };
        let correlated =
            |index: u32| 50.0 * (f64::from(index) * std::f64::consts::TAU / 40.0).sin();
        let width = |window: &Window| {
            let found = estimate(project(window, 1_000_000.0, Estimator::Robust, &needs(30, 30)));
            let interval = found.interval.unwrap();
            (interval.latest_seconds - interval.earliest_seconds) / found.seconds
        };
        assert!(width(&build(&correlated)) > 1.5 * width(&build(&independent)));
    }

    #[test]
    fn thinning_keeps_the_median_of_each_bucket_at_the_mean_time_of_the_bucket() {
        let points: Vec<Point> = (0..384_u32)
            .map(|index| {
                point(index * 10, if index % 3 == 0 { 1_000_000.0 } else { f64::from(index) })
            })
            .collect();
        let thinned = super::thin(&points);
        assert_eq!(thinned.values.len(), 128);
        assert_eq!(thinned.seconds.len(), 128);
        for (bucket, (value, seconds)) in thinned.values.iter().zip(&thinned.seconds).enumerate() {
            let first = u32::try_from(bucket).unwrap() * 3;
            assert!((value - f64::from(first + 2)).abs() < 1e-9, "bucket {bucket}: {value}");
            let last_second = 383.0 * 10.0;
            let expected = f64::from(first + 1) * 10.0 - last_second;
            assert!((seconds - expected).abs() < 1e-9, "bucket {bucket}: {seconds}");
        }
        assert_eq!(super::thin(&[]).values, Vec::<f64>::new());
    }

    #[test]
    fn a_long_history_is_thinned_for_the_fit_and_still_counted() {
        let window = line(5_000, 60, 0.0, 1.0);
        let found = estimate(project(&window, 1_000_000.0, Estimator::Robust, &needs(30, 30)));
        assert!((found.slope_per_second - 1.0).abs() < 0.01);
        assert_eq!(found.points, 5_000);
    }

    #[test]
    fn non_finite_input_has_no_robust_estimate() {
        let mut points: Vec<Point> =
            (0..60_u32).map(|index| point(index * 60, f64::from(index))).collect();
        points[10].value = f64::NAN;
        assert_eq!(
            project(&Window::new(points), 1_000.0, Estimator::Robust, &needs(30, 30)),
            Projection::Unavailable
        );
        assert_eq!(
            project(&line(60, 60, 0.0, 1.0), f64::INFINITY, Estimator::Robust, &needs(30, 30)),
            Projection::Unavailable
        );
    }

    #[test]
    fn a_series_with_one_timestamp_has_no_estimate() {
        let window = Window::new((0..40_u32).map(|index| point(5, f64::from(index))).collect());
        for estimator in Estimator::ALL {
            assert_eq!(
                project(&window, 100.0, estimator, &needs(30, 0)),
                Projection::Unavailable,
                "{estimator:?}"
            );
        }
    }

    #[test]
    fn estimators_serialize_by_their_names() {
        for estimator in Estimator::ALL {
            assert_eq!(
                serde_json::to_string(&estimator).unwrap(),
                format!("\"{}\"", estimator.as_str())
            );
        }
        assert_eq!(Estimator::default(), Estimator::LeastSquares);
    }
}
