use crate::Rng;
use crate::convert::{ceil_to_index, count_to_f64, floor_to_index};

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Interval {
    pub mean: f64,
    pub low: f64,
    pub high: f64,
}

impl Interval {
    pub fn excludes_zero(&self) -> bool {
        self.low > 0.0 || self.high < 0.0
    }

    pub fn excludes(&self, value: f64) -> bool {
        self.low > value || self.high < value
    }
}

pub fn mean(values: &[f64]) -> f64 {
    if values.is_empty() {
        f64::NAN
    } else {
        values.iter().sum::<f64>() / count_to_f64(values.len())
    }
}

pub fn percentile(sorted: &[f64], fraction: f64) -> f64 {
    if sorted.is_empty() {
        return f64::NAN;
    }
    let position = fraction.clamp(0.0, 1.0) * count_to_f64(sorted.len() - 1);
    let lower = sorted.get(floor_to_index(position)).copied().unwrap_or(f64::NAN);
    let upper = sorted.get(ceil_to_index(position)).copied().unwrap_or(f64::NAN);
    lower + (upper - lower) * (position - position.floor())
}

pub fn bootstrap_mean(values: &[f64], resamples: usize, level: f64, rng: &mut Rng) -> Interval {
    let observed = mean(values);
    if values.is_empty() || resamples == 0 {
        return Interval { mean: observed, low: f64::NAN, high: f64::NAN };
    }
    let mut means = Vec::with_capacity(resamples);
    for _ in 0..resamples {
        let mut total = 0.0;
        for _ in 0..values.len() {
            total += values.get(rng.index(values.len())).copied().unwrap_or(0.0);
        }
        means.push(total / count_to_f64(values.len()));
    }
    means.sort_by(f64::total_cmp);
    let tail = (1.0 - level.clamp(0.0, 1.0)) / 2.0;
    Interval { mean: observed, low: percentile(&means, tail), high: percentile(&means, 1.0 - tail) }
}

pub fn bootstrap_paired_difference(
    first: &[f64],
    second: &[f64],
    resamples: usize,
    level: f64,
    rng: &mut Rng,
) -> Interval {
    let differences: Vec<f64> = first.iter().zip(second).map(|(a, b)| a - b).collect();
    bootstrap_mean(&differences, resamples, level, rng)
}

pub fn wilson_interval(successes: usize, trials: usize, z: f64) -> Interval {
    if trials == 0 {
        return Interval { mean: f64::NAN, low: f64::NAN, high: f64::NAN };
    }
    let n = count_to_f64(trials);
    let p = count_to_f64(successes) / n;
    let denominator = 1.0 + z * z / n;
    let centre = (p + z * z / (2.0 * n)) / denominator;
    let margin = z * (p * (1.0 - p) / n + z * z / (4.0 * n * n)).sqrt() / denominator;
    Interval { mean: p, low: (centre - margin).max(0.0), high: (centre + margin).min(1.0) }
}

#[cfg(test)]
mod tests {
    use super::{bootstrap_mean, bootstrap_paired_difference, mean, percentile, wilson_interval};
    use crate::Rng;

    #[test]
    fn the_mean_of_nothing_is_not_a_number() {
        assert!(mean(&[]).is_nan());
        assert!((mean(&[1.0, 2.0, 6.0]) - 3.0).abs() < 1e-12);
    }

    #[test]
    fn percentiles_interpolate() {
        let values = [1.0, 2.0, 3.0, 4.0, 5.0];
        assert!((percentile(&values, 0.0) - 1.0).abs() < 1e-12);
        assert!((percentile(&values, 1.0) - 5.0).abs() < 1e-12);
        assert!((percentile(&values, 0.5) - 3.0).abs() < 1e-12);
        assert!((percentile(&values, 0.125) - 1.5).abs() < 1e-12);
        assert!(percentile(&[], 0.5).is_nan());
    }

    #[test]
    fn a_shifted_sample_has_an_interval_excluding_zero() {
        let mut rng = Rng::new(21);
        let values: Vec<f64> = (0..60).map(|_| 0.4 + 0.1 * rng.normal()).collect();
        let interval = bootstrap_mean(&values, 2_000, 0.95, &mut rng);
        assert!(interval.excludes_zero());
        assert!(interval.low < interval.mean && interval.mean < interval.high);
        assert!((interval.mean - 0.4).abs() < 0.05);
    }

    #[test]
    fn a_centred_sample_has_an_interval_containing_zero() {
        let mut rng = Rng::new(22);
        let values: Vec<f64> = (0..60).map(|_| 0.3 * rng.normal()).collect();
        let interval = bootstrap_mean(&values, 2_000, 0.95, &mut rng);
        assert!(!interval.excludes_zero());
    }

    #[test]
    fn paired_differences_use_matching_runs() {
        let mut rng = Rng::new(23);
        let first = [0.9, 0.8, 0.85, 0.95, 0.9, 0.8, 0.9, 0.85];
        let second = [0.5, 0.4, 0.45, 0.55, 0.5, 0.4, 0.5, 0.45];
        let interval = bootstrap_paired_difference(&first, &second, 1_000, 0.95, &mut rng);
        assert!((interval.mean - 0.4).abs() < 1e-9);
        assert!(interval.excludes_zero());
    }

    #[test]
    fn an_empty_sample_has_no_interval() {
        let mut rng = Rng::new(1);
        let interval = bootstrap_mean(&[], 100, 0.95, &mut rng);
        assert!(interval.low.is_nan() && interval.high.is_nan());
    }

    #[test]
    fn the_wilson_interval_brackets_the_proportion() {
        let interval = wilson_interval(96, 100, 1.96);
        assert!(interval.low < 0.96 && 0.96 < interval.high);
        assert!(interval.low > 0.9);
        let empty = wilson_interval(0, 0, 1.96);
        assert!(empty.mean.is_nan());
        let all = wilson_interval(10, 10, 1.96);
        assert!(all.high <= 1.0 && all.low > 0.6);
    }
}
