use std::collections::HashMap;
use std::mem;

use sysora_telemetry::{Timestamp, lossy_f64};

#[derive(Clone, Copy, Debug)]
struct Observation {
    value: u64,
    at: Timestamp,
}

#[derive(Clone, Debug, Default)]
pub struct RateTracker {
    previous: HashMap<String, Observation>,
}

impl RateTracker {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn rate(&mut self, key: &str, value: u64, at: Timestamp) -> Option<f64> {
        let previous = self.swap(key, Observation { value, at })?;
        let increase = value.checked_sub(previous.value)?;
        let seconds = at.seconds_since(previous.at);
        (seconds > 0.0).then(|| lossy_f64(increase) / seconds)
    }

    pub fn delta(&mut self, key: &str, value: u64) -> Option<u64> {
        let previous = self.swap(key, Observation { value, at: Timestamp::EPOCH })?;
        value.checked_sub(previous.value)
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
    use sysora_telemetry::Timestamp;

    use super::RateTracker;

    fn at(seconds: u64) -> Timestamp {
        Timestamp::from_unix_millis(seconds * 1_000)
    }

    #[test]
    fn the_first_observation_has_no_rate() {
        let mut tracker = RateTracker::new();
        assert_eq!(tracker.rate("faults", 100, at(0)), None);
    }

    #[test]
    fn the_rate_is_the_increase_per_second() {
        let mut tracker = RateTracker::new();
        tracker.rate("faults", 100, at(0));
        let rate = tracker.rate("faults", 600, at(10)).unwrap();
        assert!((rate - 50.0).abs() < 1e-9);
    }

    #[test]
    fn counter_resets_produce_no_rate_and_rebase() {
        let mut tracker = RateTracker::new();
        tracker.rate("faults", 500, at(0));
        assert_eq!(tracker.rate("faults", 10, at(10)), None);
        let rate = tracker.rate("faults", 110, at(20)).unwrap();
        assert!((rate - 10.0).abs() < 1e-9);
    }

    #[test]
    fn time_that_does_not_advance_produces_no_rate() {
        let mut tracker = RateTracker::new();
        tracker.rate("faults", 1, at(5));
        assert_eq!(tracker.rate("faults", 9, at(5)), None);
        assert_eq!(tracker.rate("faults", 19, at(4)), None);
    }

    #[test]
    fn keys_are_tracked_independently() {
        let mut tracker = RateTracker::new();
        tracker.rate("a", 0, at(0));
        tracker.rate("b", 0, at(0));
        let a = tracker.rate("a", 10, at(1)).unwrap();
        let b = tracker.rate("b", 40, at(1)).unwrap();
        assert!((a - 10.0).abs() < 1e-9);
        assert!((b - 40.0).abs() < 1e-9);
    }

    #[test]
    fn deltas_are_plain_differences() {
        let mut tracker = RateTracker::new();
        assert_eq!(tracker.delta("segments", 1_000), None);
        assert_eq!(tracker.delta("segments", 1_250), Some(250));
        assert_eq!(tracker.delta("segments", 100), None);
    }

    #[test]
    fn forgotten_keys_start_over() {
        let mut tracker = RateTracker::new();
        tracker.rate("sda", 1, at(0));
        tracker.forget("sda");
        assert!(tracker.is_empty());
        assert_eq!(tracker.rate("sda", 5, at(1)), None);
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
}
