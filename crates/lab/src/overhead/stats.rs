use serde::{Deserialize, Serialize};

const MINIMUM_SAMPLES: usize = 2;

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Interval {
    pub mean: Option<f64>,
    pub low: Option<f64>,
    pub high: Option<f64>,
}

impl Interval {
    pub const NONE: Self = Self { mean: None, low: None, high: None };
}

struct Generator(u64);

impl Generator {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }

    fn below(&mut self, bound: usize) -> usize {
        let bound = u64::try_from(bound).unwrap_or(u64::MAX).max(1);
        usize::try_from(self.next() % bound).unwrap_or(0)
    }
}

fn mean(values: &[f64]) -> f64 {
    values.iter().sum::<f64>() / f64::from(u32::try_from(values.len()).unwrap_or(u32::MAX))
}

pub fn bootstrap_mean(values: &[f64], resamples: usize, level: f64, seed: u64) -> Interval {
    if values.is_empty() {
        return Interval::NONE;
    }
    let observed = mean(values);
    if values.len() < MINIMUM_SAMPLES {
        return Interval { mean: Some(observed), low: None, high: None };
    }
    let mut generator = Generator(seed.max(1));
    let mut means: Vec<f64> = (0..resamples)
        .map(|_| {
            let total: f64 = (0..values.len()).map(|_| values[generator.below(values.len())]).sum();
            total / f64::from(u32::try_from(values.len()).unwrap_or(u32::MAX))
        })
        .collect();
    means.sort_by(f64::total_cmp);
    let tail = (1.0 - level) / 2.0;
    let pick = |fraction: f64| {
        let position = fraction * f64::from(u32::try_from(means.len() - 1).unwrap_or(u32::MAX));
        let index = format!("{position:.0}").parse::<usize>().unwrap_or(0);
        means.get(index.min(means.len() - 1)).copied()
    };
    Interval { mean: Some(observed), low: pick(tail), high: pick(1.0 - tail) }
}

pub fn paired_change(
    without: &[f64],
    with: &[f64],
    resamples: usize,
    level: f64,
    seed: u64,
) -> Interval {
    let changes: Vec<f64> = without
        .iter()
        .zip(with)
        .filter(|(base, _)| **base > 0.0)
        .map(|(base, other)| (other - base) / base * 100.0)
        .collect();
    bootstrap_mean(&changes, resamples, level, seed)
}

#[cfg(test)]
mod tests {
    use super::{Interval, bootstrap_mean, paired_change};

    #[test]
    fn an_empty_sample_has_no_interval() {
        assert_eq!(bootstrap_mean(&[], 100, 0.95, 1), Interval::NONE);
    }

    #[test]
    fn one_value_has_a_mean_and_no_interval() {
        let interval = bootstrap_mean(&[4.0], 100, 0.95, 1);
        assert_eq!(interval.mean, Some(4.0));
        assert_eq!(interval.low, None);
        assert_eq!(interval.high, None);
    }

    #[test]
    fn the_interval_contains_the_mean_and_is_repeatable() {
        let values = [1.0, 2.0, 3.0, 4.0, 5.0, 6.0, 7.0, 8.0];
        let first = bootstrap_mean(&values, 1000, 0.95, 7);
        let second = bootstrap_mean(&values, 1000, 0.95, 7);
        assert_eq!(first, second);
        let (low, high) = (first.low.unwrap(), first.high.unwrap());
        assert!(low <= 4.5 && 4.5 <= high, "{low} {high}");
        assert!(low >= 1.0 && high <= 8.0);
    }

    #[test]
    fn identical_values_give_a_degenerate_interval() {
        let interval = bootstrap_mean(&[3.0; 6], 200, 0.9, 3);
        assert_eq!((interval.low, interval.high), (Some(3.0), Some(3.0)));
    }

    #[test]
    fn a_paired_change_is_a_percentage_of_the_base() {
        let interval = paired_change(&[10.0, 20.0, 40.0], &[11.0, 22.0, 44.0], 200, 0.95, 5);
        assert!((interval.mean.unwrap() - 10.0).abs() < 1e-9);
        assert_eq!(paired_change(&[0.0], &[1.0], 10, 0.95, 1), Interval::NONE);
    }
}
