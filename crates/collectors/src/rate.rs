use std::collections::HashMap;
use std::mem;
use std::time::Duration;

use sysora_telemetry::lossy_f64;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Step<T> {
    Warming,
    Stalled,
    Reset,
    Value(T),
}

impl<T> Step<T> {
    pub fn value(self) -> Option<T> {
        match self {
            Self::Value(value) => Some(value),
            Self::Warming | Self::Stalled | Self::Reset => None,
        }
    }

    pub const fn is_reset(&self) -> bool {
        matches!(self, Self::Reset)
    }
}

#[derive(Clone, Copy, Debug)]
struct Observation {
    value: u64,
    elapsed: Duration,
}

#[derive(Clone, Debug, Default)]
pub struct RateTracker {
    previous: HashMap<String, Observation>,
}

impl RateTracker {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn rate(&mut self, key: &str, value: u64, elapsed: Duration) -> Step<f64> {
        let Some(previous) = self.swap(key, Observation { value, elapsed }) else {
            return Step::Warming;
        };
        let Some(increase) = value.checked_sub(previous.value) else {
            return Step::Reset;
        };
        let seconds = elapsed.saturating_sub(previous.elapsed).as_secs_f64();
        if seconds > 0.0 { Step::Value(lossy_f64(increase) / seconds) } else { Step::Stalled }
    }

    pub fn delta(&mut self, key: &str, value: u64) -> Step<u64> {
        let Some(previous) = self.swap(key, Observation { value, elapsed: Duration::ZERO }) else {
            return Step::Warming;
        };
        value.checked_sub(previous.value).map_or(Step::Reset, Step::Value)
    }

    pub fn forget(&mut self, key: &str) {
        self.previous.remove(key);
    }

    pub fn retain(&mut self, mut keep: impl FnMut(&str) -> bool) {
        self.previous.retain(|key, _| keep(key));
    }

    pub fn len(&self) -> usize {
        self.previous.len()
    }

    pub fn is_empty(&self) -> bool {
        self.previous.is_empty()
    }

    fn swap(&mut self, key: &str, current: Observation) -> Option<Observation> {
        if let Some(slot) = self.previous.get_mut(key) {
            return Some(mem::replace(slot, current));
        }
        self.previous.insert(key.to_owned(), current);
        None
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::{RateTracker, Step};

    fn at(seconds: u64) -> Duration {
        Duration::from_secs(seconds)
    }

    fn close(step: Step<f64>, expected: f64) {
        let value = step.value().unwrap_or_else(|| panic!("expected a value, got {step:?}"));
        assert!((value - expected).abs() < 1e-9, "expected {expected}, got {value}");
    }

    #[test]
    fn the_first_observation_is_warming() {
        let mut tracker = RateTracker::new();
        assert_eq!(tracker.rate("faults", 100, at(0)), Step::Warming);
        assert_eq!(tracker.delta("periods", 100), Step::Warming);
    }

    #[test]
    fn the_rate_is_the_increase_per_second() {
        let mut tracker = RateTracker::new();
        tracker.rate("faults", 100, at(0));
        close(tracker.rate("faults", 600, at(10)), 50.0);
    }

    #[test]
    fn a_counter_that_decreases_is_a_reset_and_the_next_round_rebases() {
        let mut tracker = RateTracker::new();
        tracker.rate("faults", 500, at(0));
        assert_eq!(tracker.rate("faults", 10, at(10)), Step::Reset);
        close(tracker.rate("faults", 110, at(20)), 10.0);
    }

    #[test]
    fn an_unchanged_counter_is_a_zero_rate_and_not_a_reset() {
        let mut tracker = RateTracker::new();
        tracker.rate("faults", 7, at(0));
        close(tracker.rate("faults", 7, at(5)), 0.0);
    }

    #[test]
    fn time_that_does_not_advance_is_stalled_and_never_a_value() {
        let mut tracker = RateTracker::new();
        tracker.rate("faults", 1, at(5));
        assert_eq!(tracker.rate("faults", 9, at(5)), Step::Stalled);
        assert_eq!(tracker.rate("faults", 19, at(4)), Step::Stalled);
    }

    #[test]
    fn an_interval_is_measured_on_the_elapsed_clock_alone() {
        let mut tracker = RateTracker::new();
        tracker.rate("bytes", 0, Duration::from_millis(1_000));
        close(tracker.rate("bytes", 500, Duration::from_millis(1_500)), 1_000.0);
    }

    #[test]
    fn keys_are_tracked_independently() {
        let mut tracker = RateTracker::new();
        tracker.rate("a", 0, at(0));
        tracker.rate("b", 0, at(0));
        close(tracker.rate("a", 10, at(1)), 10.0);
        close(tracker.rate("b", 40, at(1)), 40.0);
    }

    #[test]
    fn deltas_are_plain_differences_and_decreases_are_resets() {
        let mut tracker = RateTracker::new();
        tracker.delta("segments", 1_000);
        assert_eq!(tracker.delta("segments", 1_250), Step::Value(250));
        assert_eq!(tracker.delta("segments", 100), Step::Reset);
        assert_eq!(tracker.delta("segments", 130), Step::Value(30));
    }

    #[test]
    fn forgotten_keys_start_over() {
        let mut tracker = RateTracker::new();
        tracker.rate("sda", 9, at(0));
        tracker.forget("sda");
        assert!(tracker.is_empty());
        assert_eq!(tracker.rate("sda", 5, at(2)), Step::Warming);
    }

    #[test]
    fn retain_drops_keys_the_predicate_rejects() {
        let mut tracker = RateTracker::new();
        for key in ["eth0/rx", "eth0/tx", "eth1/rx"] {
            tracker.rate(key, 0, at(0));
        }
        tracker.retain(|key| key.starts_with("eth0"));
        assert_eq!(tracker.len(), 2);
    }

    #[test]
    fn only_a_reset_is_a_reset() {
        assert!(Step::<f64>::Reset.is_reset());
        assert!(!Step::<f64>::Warming.is_reset());
        assert!(!Step::<f64>::Stalled.is_reset());
        assert!(!Step::Value(1.0).is_reset());
    }
}
