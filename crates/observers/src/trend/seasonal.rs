use sysora_event_engine::Point;
use sysora_telemetry::{Timestamp, count_as_f64};

use super::robust::{Line, median};

pub(crate) const PERIOD_SECONDS: f64 = 86_400.0;
pub(crate) const SCAN_STEP_SECONDS: f64 = 900.0;
const BINS: usize = 24;
const BIN_MILLIS: u64 = 3_600_000;
const PERIOD_MILLIS: u64 = BIN_MILLIS * 24;
const MIN_PERIODS: f64 = 2.0;
const MIN_POINTS_PER_BIN: usize = 3;
const MAX_NOISE_RATIO: f64 = 0.7;

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Skipped {
    FewerThanTwoPeriods { span_seconds: f64 },
    SparseBins,
    NoDailyPattern { noise_ratio: f64 },
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Profile {
    offsets: [f64; BINS],
    pub amplitude: f64,
    pub noise_ratio: f64,
}

pub(crate) fn bin_of(at: Timestamp) -> usize {
    let within = at.as_unix_millis() % PERIOD_MILLIS;
    usize::try_from(within / BIN_MILLIS).unwrap_or(0).min(BINS - 1)
}

fn spread_of(values: &[f64]) -> f64 {
    let mut centered = values.to_vec();
    let middle = median(&mut centered);
    let mut deviations: Vec<f64> = values.iter().map(|value| (value - middle).abs()).collect();
    median(&mut deviations)
}

pub(crate) fn estimate(points: &[Point], line: &Line) -> Result<Profile, Skipped> {
    let (Some(first), Some(last)) = (points.first(), points.last()) else {
        return Err(Skipped::FewerThanTwoPeriods { span_seconds: 0.0 });
    };
    let span_seconds = last.at.seconds_since(first.at);
    if span_seconds < MIN_PERIODS * PERIOD_SECONDS {
        return Err(Skipped::FewerThanTwoPeriods { span_seconds });
    }
    let mut per_bin: Vec<Vec<f64>> = vec![Vec::new(); BINS];
    let mut residuals = Vec::with_capacity(points.len());
    for point in points {
        let elapsed = -last.at.seconds_since(point.at);
        let residual = point.value - (line.level_now + line.slope * elapsed);
        per_bin[bin_of(point.at)].push(residual);
        residuals.push(residual);
    }
    if per_bin.iter().any(|bin| bin.len() < MIN_POINTS_PER_BIN) {
        return Err(Skipped::SparseBins);
    }
    let mut offsets = [0.0; BINS];
    for (offset, bin) in offsets.iter_mut().zip(per_bin.iter_mut()) {
        *offset = median(bin);
    }
    let center = median(&mut offsets.to_vec());
    for offset in &mut offsets {
        *offset -= center;
    }
    let before = spread_of(&residuals);
    let after_values: Vec<f64> = points
        .iter()
        .zip(&residuals)
        .map(|(point, residual)| residual - offsets[bin_of(point.at)])
        .collect();
    let after = spread_of(&after_values);
    let noise_ratio = if before > f64::EPSILON { after / before } else { 1.0 };
    if noise_ratio > MAX_NOISE_RATIO {
        return Err(Skipped::NoDailyPattern { noise_ratio });
    }
    let highest = offsets.iter().copied().fold(f64::NEG_INFINITY, f64::max);
    let lowest = offsets.iter().copied().fold(f64::INFINITY, f64::min);
    Ok(Profile { offsets, amplitude: highest - lowest, noise_ratio })
}

impl Profile {
    pub(crate) fn offset_at(&self, at: Timestamp) -> f64 {
        self.offsets[bin_of(at)]
    }

    pub(crate) fn remove_from(&self, points: &[Point]) -> Vec<Point> {
        points
            .iter()
            .map(|point| Point { at: point.at, value: point.value - self.offset_at(point.at) })
            .collect()
    }
}

pub(crate) fn first_crossing(
    path: impl Fn(f64) -> f64,
    limit: f64,
    toward: f64,
    cap_seconds: f64,
) -> Option<f64> {
    let reached = |value: f64| (value - limit) * toward >= 0.0;
    let mut previous = path(0.0);
    if reached(previous) {
        return Some(0.0);
    }
    let steps = super::robust::whole(cap_seconds / SCAN_STEP_SECONDS);
    for step in 1..=steps {
        let seconds = count_as_f64(step) * SCAN_STEP_SECONDS;
        let value = path(seconds);
        if reached(value) {
            let share = (limit - previous) / (value - previous);
            return Some(seconds - SCAN_STEP_SECONDS * (1.0 - share.clamp(0.0, 1.0)));
        }
        previous = value;
    }
    None
}

#[cfg(test)]
mod tests {
    use sysora_event_engine::Point;
    use sysora_telemetry::Timestamp;

    use super::{PERIOD_SECONDS, Skipped, bin_of, estimate, first_crossing};
    use crate::trend::robust::{theil_sen, thin};

    const DAY_MILLIS: u64 = 86_400_000;

    fn at(seconds: u64) -> Timestamp {
        Timestamp::from_unix_millis(DAY_MILLIS * 19_000 + seconds * 1_000)
    }

    fn cyclic(tenths_of_days: u64, trend: f64, swing: f64) -> Vec<Point> {
        let count = tenths_of_days * 24 * 6 / 10;
        (0..count)
            .map(|index| {
                let seconds = index * 600;
                let phase = f64::from(u32::try_from(seconds % 86_400).unwrap()) / PERIOD_SECONDS;
                let value = 1_000.0
                    + trend * f64::from(u32::try_from(seconds).unwrap())
                    + swing * (phase * std::f64::consts::TAU).sin();
                Point { at: at(seconds), value }
            })
            .collect()
    }

    #[test]
    fn the_bin_is_the_hour_of_the_day_in_utc() {
        assert_eq!(bin_of(Timestamp::from_unix_millis(0)), 0);
        assert_eq!(bin_of(Timestamp::from_unix_millis(3_599_999)), 0);
        assert_eq!(bin_of(Timestamp::from_unix_millis(3_600_000)), 1);
        assert_eq!(bin_of(Timestamp::from_unix_millis(86_399_999)), 23);
        assert_eq!(bin_of(Timestamp::from_unix_millis(86_400_000)), 0);
    }

    #[test]
    fn two_full_days_with_a_clear_cycle_give_a_profile_that_removes_most_of_it() {
        let points = cyclic(30, 0.001, 40.0);
        let line = theil_sen(&thin(&points)).unwrap();
        let profile = estimate(&points, &line).unwrap();
        assert!(profile.amplitude > 60.0 && profile.amplitude < 100.0, "{}", profile.amplitude);
        assert!(profile.noise_ratio < 0.5, "{}", profile.noise_ratio);
        let flattened = profile.remove_from(&points);
        let refit = theil_sen(&thin(&flattened)).unwrap();
        assert!((refit.slope - 0.001).abs() < 2e-5, "{}", refit.slope);
    }

    #[test]
    fn less_than_two_periods_is_never_enough() {
        let points = cyclic(19, 0.0, 40.0);
        let line = theil_sen(&thin(&points)).unwrap();
        let Err(Skipped::FewerThanTwoPeriods { span_seconds }) = estimate(&points, &line) else {
            panic!("expected the short span to be refused");
        };
        assert!(span_seconds < 2.0 * PERIOD_SECONDS);
        assert_eq!(estimate(&[], &line), Err(Skipped::FewerThanTwoPeriods { span_seconds: 0.0 }));
    }

    #[test]
    fn a_trend_with_no_daily_pattern_is_not_given_one() {
        let points: Vec<Point> = (0..432_u64)
            .map(|index| {
                let wobble = f64::from(u32::try_from(index % 7).unwrap()) * 3.0;
                Point {
                    at: at(index * 600),
                    value: 500.0 + 0.002 * f64::from(u32::try_from(index * 600).unwrap()) + wobble,
                }
            })
            .collect();
        let line = theil_sen(&thin(&points)).unwrap();
        assert!(matches!(estimate(&points, &line), Err(Skipped::NoDailyPattern { .. })));
    }

    #[test]
    fn bins_without_enough_points_are_refused() {
        let mut kept_in_the_bin = 0;
        let points: Vec<Point> = cyclic(30, 0.0, 40.0)
            .into_iter()
            .filter(|point| {
                if bin_of(point.at) != 7 {
                    return true;
                }
                kept_in_the_bin += 1;
                kept_in_the_bin <= 2
            })
            .collect();
        let line = theil_sen(&thin(&points)).unwrap();
        assert_eq!(estimate(&points, &line), Err(Skipped::SparseBins));
    }

    #[test]
    fn the_first_crossing_is_found_by_stepping_and_refined_inside_the_step() {
        let found = first_crossing(|seconds| 100.0 - 0.1 * seconds, 0.0, -1.0, 100_000.0).unwrap();
        assert!((found - 1_000.0).abs() < 1e-6, "{found}");
        assert_eq!(first_crossing(|seconds| 10.0 + seconds, 0.0, -1.0, 3_600.0), None);
        assert_eq!(first_crossing(|_| -1.0, 0.0, -1.0, 3_600.0), Some(0.0));
    }
}
