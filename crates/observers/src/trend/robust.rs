use sysora_event_engine::Point;
use sysora_telemetry::count_as_f64;

pub(crate) const MAX_FIT_POINTS: usize = 128;
pub(crate) const Z_EIGHTY_PERCENT: f64 = 1.281_551_565_5;
const MIN_SLOPES: usize = 3;
const MAX_AUTOCORRELATION: f64 = 0.95;
pub(crate) const NORMAL_SCALE_OF_MAD: f64 = 1.482_602_218_5;
const MEDIAN_STANDARD_ERROR: f64 = 1.253_314_137_3;
const RECENT_DIVISOR: usize = 4;
const MIN_RECENT_POINTS: usize = 5;

#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Thinned {
    pub seconds: Vec<f64>,
    pub values: Vec<f64>,
}

impl Thinned {
    pub(crate) fn len(&self) -> usize {
        self.values.len()
    }

    pub(crate) fn tail(&self, from: usize) -> Self {
        Self { seconds: self.seconds[from..].to_vec(), values: self.values[from..].to_vec() }
    }

    pub(crate) fn head(&self, to: usize) -> Self {
        Self { seconds: self.seconds[..to].to_vec(), values: self.values[..to].to_vec() }
    }
}

pub(crate) fn median(values: &mut [f64]) -> f64 {
    if values.is_empty() {
        return f64::NAN;
    }
    values.sort_by(f64::total_cmp);
    let middle = values.len() / 2;
    if values.len() % 2 == 1 {
        values[middle]
    } else {
        f64::midpoint(values[middle - 1], values[middle])
    }
}

pub(crate) fn thin(points: &[Point]) -> Thinned {
    let Some(last) = points.last() else {
        return Thinned::default();
    };
    let offset = |point: &Point| -last.at.seconds_since(point.at);
    if points.len() <= MAX_FIT_POINTS {
        return Thinned {
            seconds: points.iter().map(offset).collect(),
            values: points.iter().map(|point| point.value).collect(),
        };
    }
    let mut thinned = Thinned::default();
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

pub(crate) fn lag_one_autocorrelation(residuals: &[f64]) -> f64 {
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
pub(crate) fn whole(value: f64) -> usize {
    value.max(0.0) as usize
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Line {
    pub slope: f64,
    pub level_now: f64,
    pub slope_low: f64,
    pub slope_high: f64,
    pub residual_scale: f64,
    pub effective_points: f64,
    pub recent_offset: f64,
    pub points: usize,
}

impl Line {
    pub(crate) fn level_error(&self) -> f64 {
        MEDIAN_STANDARD_ERROR * self.residual_scale / self.effective_points.max(1.0).sqrt()
    }

    pub(crate) fn misfit(&self) -> bool {
        let recent = count_as_f64(recent_count(self.points));
        let recent_effective =
            (recent * self.effective_points / count_as_f64(self.points)).max(1.0);
        let tolerance = 2.0 * MEDIAN_STANDARD_ERROR * self.residual_scale / recent_effective.sqrt();
        self.recent_offset.abs() > tolerance
    }
}

pub(crate) fn observation_scale(points: &[Point], line: &Line) -> f64 {
    let Some(last) = points.last() else { return 0.0 };
    let mut deviations: Vec<f64> = points
        .iter()
        .map(|point| {
            let elapsed = -last.at.seconds_since(point.at);
            (point.value - (line.level_now + line.slope * elapsed)).abs()
        })
        .collect();
    NORMAL_SCALE_OF_MAD * median(&mut deviations)
}

fn recent_count(points: usize) -> usize {
    (points / RECENT_DIVISOR).max(MIN_RECENT_POINTS).min(points)
}

pub(crate) fn theil_sen(thinned: &Thinned) -> Option<Line> {
    let count = thinned.len();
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
    let intercepts: Vec<f64> = thinned
        .values
        .iter()
        .zip(&thinned.seconds)
        .map(|(value, seconds)| value - slope * seconds)
        .collect();
    let level_now = median(&mut intercepts.clone());
    let residuals: Vec<f64> = intercepts.iter().map(|intercept| intercept - level_now).collect();
    let rho = lag_one_autocorrelation(&residuals);
    let inflation = ((1.0 + rho) / (1.0 - rho)).sqrt();
    let n = count_as_f64(count);
    let spread = Z_EIGHTY_PERCENT * (n * (n - 1.0) * (2.0 * n + 5.0) / 18.0).sqrt() * inflation;
    let total = count_as_f64(pairs);
    let low = whole((total - spread) / 2.0).saturating_sub(1);
    let high = whole(f64::midpoint(total, spread).ceil()).min(pairs - 1);
    let mut magnitudes: Vec<f64> = residuals.iter().map(|residual| residual.abs()).collect();
    let mut recent: Vec<f64> = residuals[count - recent_count(count)..].to_vec();
    let line = Line {
        slope,
        level_now,
        slope_low: slopes[low],
        slope_high: slopes[high],
        residual_scale: NORMAL_SCALE_OF_MAD * median(&mut magnitudes),
        effective_points: n * (1.0 - rho) / (1.0 + rho),
        recent_offset: median(&mut recent),
        points: count,
    };
    let finite = [
        line.slope,
        line.level_now,
        line.slope_low,
        line.slope_high,
        line.residual_scale,
        line.effective_points,
        line.recent_offset,
    ]
    .iter()
    .all(|value| value.is_finite());
    finite.then_some(line)
}

#[cfg(test)]
mod tests {
    use sysora_event_engine::Point;
    use sysora_telemetry::Timestamp;

    use super::{MAX_FIT_POINTS, Thinned, lag_one_autocorrelation, median, theil_sen, thin};

    fn point(seconds: u32, value: f64) -> Point {
        Point { at: Timestamp::from_unix_millis(u64::from(seconds) * 1_000), value }
    }

    fn series(count: u32, step: u32, wobble: &dyn Fn(u32) -> f64, slope: f64) -> Vec<Point> {
        (0..count)
            .map(|index| {
                point(index * step, 100.0 + slope * f64::from(index * step) + wobble(index))
            })
            .collect()
    }

    #[test]
    fn thinning_keeps_the_median_of_each_bucket_at_the_mean_time_of_the_bucket() {
        let points: Vec<Point> = (0..384_u32)
            .map(|index| {
                point(index * 10, if index % 3 == 0 { 1_000_000.0 } else { f64::from(index) })
            })
            .collect();
        let thinned = thin(&points);
        assert_eq!(thinned.values.len(), MAX_FIT_POINTS);
        assert_eq!(thinned.seconds.len(), MAX_FIT_POINTS);
        for (bucket, (value, seconds)) in thinned.values.iter().zip(&thinned.seconds).enumerate() {
            let first = u32::try_from(bucket).unwrap() * 3;
            assert!((value - f64::from(first + 2)).abs() < 1e-9, "bucket {bucket}: {value}");
            let last_second = 383.0 * 10.0;
            let expected = f64::from(first + 1) * 10.0 - last_second;
            assert!((seconds - expected).abs() < 1e-9, "bucket {bucket}: {seconds}");
        }
        assert_eq!(thin(&[]), Thinned::default());
    }

    #[test]
    fn a_short_series_is_not_thinned_and_its_times_end_at_zero() {
        let points = series(5, 60, &|_| 0.0, 1.0);
        let thinned = thin(&points);
        assert_eq!(thinned.len(), 5);
        assert_eq!(thinned.seconds.last().copied(), Some(0.0));
        assert_eq!(thinned.seconds.first().copied(), Some(-240.0));
    }

    #[test]
    fn the_median_of_nothing_is_not_a_number_and_of_two_is_their_midpoint() {
        assert!(median(&mut []).is_nan());
        assert_eq!(median(&mut [3.0, 1.0]), 2.0);
        assert_eq!(median(&mut [5.0, 1.0, 3.0]), 3.0);
    }

    #[test]
    fn the_autocorrelation_is_read_in_time_order_and_not_after_sorting() {
        let alternating: Vec<f64> =
            (0..60_u32).map(|index| if index % 2 == 0 { 1.0 } else { -1.0 }).collect();
        assert_eq!(lag_one_autocorrelation(&alternating), 0.0);
        let slow: Vec<f64> =
            (0..60_u32).map(|index| f64::from(index).sin() * 0.1 + f64::from(index)).collect();
        assert!(lag_one_autocorrelation(&slow) > 0.9);
        let mut sorted = alternating.clone();
        sorted.sort_by(f64::total_cmp);
        assert!(lag_one_autocorrelation(&sorted) > 0.9);
    }

    #[test]
    fn white_noise_leaves_the_slope_range_narrow_and_slow_noise_widens_it() {
        let pattern = [1.0, -1.0, -1.0, 1.0, 1.0, 1.0, -1.0, 1.0, -1.0, -1.0];
        let independent =
            series(120, 60, &|index| 50.0 * pattern[usize::try_from(index % 10).unwrap()], 0.5);
        let correlated = series(
            120,
            60,
            &|index| 50.0 * (f64::from(index) * std::f64::consts::TAU / 40.0).sin(),
            0.5,
        );
        let narrow = theil_sen(&thin(&independent)).unwrap();
        let wide = theil_sen(&thin(&correlated)).unwrap();
        let width = |line: &super::Line| line.slope_high - line.slope_low;
        assert!(wide.effective_points < 0.2 * narrow.effective_points);
        assert!(width(&narrow) < 0.01, "{}", width(&narrow));
        assert!(width(&wide) > 0.01, "{}", width(&wide));
    }

    #[test]
    fn a_clean_line_has_no_residual_spread_and_every_point_counts() {
        let line = theil_sen(&thin(&series(60, 60, &|_| 0.0, 0.25))).unwrap();
        assert!((line.slope - 0.25).abs() < 1e-12);
        assert!(line.residual_scale < 1e-6);
        assert!((line.effective_points - 60.0).abs() < 1e-9);
        assert!(!line.misfit());
        assert_eq!(line.points, 60);
    }

    #[test]
    fn a_recent_level_shift_that_the_line_does_not_pass_through_is_a_misfit() {
        let mut points = series(120, 60, &|index| f64::from(index % 3), 0.1);
        for point in points.iter_mut().skip(80) {
            point.value += 400.0;
        }
        let line = theil_sen(&thin(&points)).unwrap();
        assert!(line.misfit(), "{line:?}");
        let calm = theil_sen(&thin(&series(120, 60, &|index| f64::from(index % 3), 0.1))).unwrap();
        assert!(!calm.misfit(), "{calm:?}");
    }

    #[test]
    fn fewer_than_three_pairs_or_one_timestamp_give_no_line() {
        let two = Thinned { seconds: vec![-60.0, 0.0], values: vec![1.0, 2.0] };
        assert_eq!(theil_sen(&two), None);
        let same = Thinned { seconds: vec![0.0; 10], values: vec![1.0; 10] };
        assert_eq!(theil_sen(&same), None);
    }
}
