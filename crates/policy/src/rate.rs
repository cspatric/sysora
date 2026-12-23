use std::collections::{BTreeMap, VecDeque};
use std::time::Duration;

use sysora_telemetry::Timestamp;
use thiserror::Error;

pub const MAX_RATE_CALLS: u32 = 1_000;
pub const MIN_RATE_PERIOD: Duration = Duration::from_secs(1);
pub const MAX_RATE_PERIOD: Duration = Duration::from_secs(7 * 24 * 3_600);

#[derive(Debug, Error, PartialEq, Eq)]
pub enum RateError {
    #[error("a rate limit allows between 1 and {MAX_RATE_CALLS} calls")]
    Calls,
    #[error("the period of a rate limit is between 1 second and 7 days")]
    Period,
    #[error("`{0}` is not a duration, write for example 10m or 1h")]
    Duration(String),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RateLimit {
    calls: u32,
    per: Duration,
}

impl RateLimit {
    pub fn new(calls: u32, per: Duration) -> Result<Self, RateError> {
        if calls == 0 || calls > MAX_RATE_CALLS {
            return Err(RateError::Calls);
        }
        if per < MIN_RATE_PERIOD || per > MAX_RATE_PERIOD {
            return Err(RateError::Period);
        }
        Ok(Self { calls, per })
    }

    pub fn parse(calls: u32, per: &str) -> Result<Self, RateError> {
        let period = sysora_telemetry::duration::parse(per)
            .map_err(|_| RateError::Duration(per.chars().take(24).collect()))?;
        Self::new(calls, period)
    }

    pub fn calls(&self) -> u32 {
        self.calls
    }

    pub fn per(&self) -> Duration {
        self.per
    }

    pub fn describe(&self) -> String {
        format!("{} per {}", self.calls, sysora_telemetry::duration::format(self.per))
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RateSnapshot {
    counts: BTreeMap<String, u32>,
}

impl RateSnapshot {
    pub fn new() -> Self {
        Self::default()
    }

    #[must_use]
    pub fn with(mut self, rule: &str, count: u32) -> Self {
        self.counts.insert(rule.to_owned(), count);
        self
    }

    pub fn count(&self, rule: &str) -> u32 {
        self.counts.get(rule).copied().unwrap_or(0)
    }
}

#[derive(Clone, Debug, Default)]
pub struct RateLedger {
    events: BTreeMap<String, VecDeque<Timestamp>>,
}

impl RateLedger {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn record(&mut self, rule: &str, limit: &RateLimit, at: Timestamp) {
        let queue = self.events.entry(rule.to_owned()).or_default();
        let cutoff = at.saturating_sub(limit.per);
        while queue.front().is_some_and(|oldest| *oldest <= cutoff) {
            queue.pop_front();
        }
        queue.push_back(at);
        let capacity = usize::try_from(limit.calls).unwrap_or(usize::MAX);
        while queue.len() > capacity {
            queue.pop_front();
        }
    }

    pub fn snapshot<'a>(
        &self,
        limits: impl IntoIterator<Item = (&'a str, &'a RateLimit)>,
        now: Timestamp,
    ) -> RateSnapshot {
        let mut counts = BTreeMap::new();
        for (rule, limit) in limits {
            let Some(queue) = self.events.get(rule) else {
                continue;
            };
            let cutoff = now.saturating_sub(limit.per);
            let inside = queue.iter().filter(|event| **event > cutoff).count();
            counts.insert(rule.to_owned(), u32::try_from(inside).unwrap_or(u32::MAX));
        }
        RateSnapshot { counts }
    }

    pub fn retain<'a>(&mut self, limits: impl IntoIterator<Item = (&'a str, &'a RateLimit)>) {
        let kept: BTreeMap<&str, usize> = limits
            .into_iter()
            .map(|(rule, limit)| (rule, usize::try_from(limit.calls).unwrap_or(usize::MAX)))
            .collect();
        self.events.retain(|rule, queue| match kept.get(rule.as_str()) {
            Some(capacity) => {
                while queue.len() > *capacity {
                    queue.pop_front();
                }
                true
            }
            None => false,
        });
    }

    pub fn entries(&self) -> BTreeMap<String, Vec<Timestamp>> {
        self.events
            .iter()
            .map(|(rule, queue)| (rule.clone(), queue.iter().copied().collect()))
            .collect()
    }

    pub fn from_entries(entries: BTreeMap<String, Vec<Timestamp>>) -> Self {
        let events = entries
            .into_iter()
            .map(|(rule, mut times)| {
                times.sort();
                (rule, times.into_iter().collect::<VecDeque<_>>())
            })
            .collect();
        Self { events }
    }

    pub fn len(&self) -> usize {
        self.events.values().map(VecDeque::len).sum()
    }

    pub fn is_empty(&self) -> bool {
        self.events.values().all(VecDeque::is_empty)
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use sysora_telemetry::Timestamp;

    use super::{MAX_RATE_CALLS, RateError, RateLedger, RateLimit, RateSnapshot};

    fn at(seconds: u64) -> Timestamp {
        Timestamp::from_unix_millis(seconds * 1_000)
    }

    fn limit(calls: u32, seconds: u64) -> RateLimit {
        RateLimit::new(calls, Duration::from_secs(seconds)).unwrap()
    }

    #[test]
    fn limits_have_bounded_calls_and_periods() {
        assert_eq!(RateLimit::new(0, Duration::from_secs(60)), Err(RateError::Calls));
        assert_eq!(
            RateLimit::new(MAX_RATE_CALLS + 1, Duration::from_secs(60)),
            Err(RateError::Calls)
        );
        assert_eq!(RateLimit::new(1, Duration::from_millis(999)), Err(RateError::Period));
        assert_eq!(
            RateLimit::new(1, Duration::from_secs(7 * 24 * 3_600 + 1)),
            Err(RateError::Period)
        );
        assert!(RateLimit::new(MAX_RATE_CALLS, Duration::from_secs(7 * 24 * 3_600)).is_ok());
        assert_eq!(RateLimit::parse(5, "1h").unwrap().per(), Duration::from_secs(3_600));
        assert!(matches!(RateLimit::parse(5, "soon"), Err(RateError::Duration(_))));
        assert_eq!(limit(5, 3_600).describe(), "5 per 1h");
    }

    #[test]
    fn the_snapshot_counts_events_inside_the_period_only() {
        let limit = limit(10, 60);
        let mut ledger = RateLedger::new();
        for second in [0, 10, 20, 70] {
            ledger.record("r1", &limit, at(second));
        }
        let limits = [("r1", &limit)];
        assert_eq!(ledger.snapshot(limits, at(75)).count("r1"), 2);
        assert_eq!(ledger.snapshot(limits, at(79)).count("r1"), 2);
        assert_eq!(ledger.snapshot(limits, at(80)).count("r1"), 1);
        assert_eq!(ledger.snapshot(limits, at(131)).count("r1"), 0);
        assert_eq!(ledger.snapshot(limits, at(75)).count("other"), 0);
    }

    #[test]
    fn an_event_exactly_one_period_old_no_longer_counts() {
        let limit = limit(3, 60);
        let mut ledger = RateLedger::new();
        ledger.record("r1", &limit, at(100));
        assert_eq!(ledger.snapshot([("r1", &limit)], at(159)).count("r1"), 1);
        assert_eq!(ledger.snapshot([("r1", &limit)], at(160)).count("r1"), 0);
    }

    #[test]
    fn events_from_the_future_still_count() {
        let limit = limit(3, 60);
        let mut ledger = RateLedger::new();
        ledger.record("r1", &limit, at(1_000));
        assert_eq!(ledger.snapshot([("r1", &limit)], at(500)).count("r1"), 1);
    }

    #[test]
    fn the_ledger_keeps_at_most_the_allowed_calls_per_rule() {
        let limit = limit(3, 3_600);
        let mut ledger = RateLedger::new();
        for second in 0..50 {
            ledger.record("r1", &limit, at(second));
        }
        assert_eq!(ledger.len(), 3);
        assert_eq!(ledger.snapshot([("r1", &limit)], at(60)).count("r1"), 3);
        assert!(!ledger.is_empty());
    }

    #[test]
    fn retaining_drops_rules_that_left_the_policy_and_trims_the_rest() {
        let wide = limit(5, 60);
        let narrow = limit(2, 60);
        let mut ledger = RateLedger::new();
        for second in 0..5 {
            ledger.record("keep", &wide, at(second));
            ledger.record("gone", &wide, at(second));
        }
        ledger.retain([("keep", &narrow)]);
        assert_eq!(ledger.len(), 2);
        assert!(ledger.entries().contains_key("keep"));
        assert!(!ledger.entries().contains_key("gone"));
    }

    #[test]
    fn entries_round_trip_and_are_sorted_on_import() {
        let limit = limit(5, 60);
        let mut ledger = RateLedger::new();
        ledger.record("r1", &limit, at(10));
        ledger.record("r1", &limit, at(20));
        let mut entries = ledger.entries();
        entries.get_mut("r1").unwrap().reverse();
        let restored = RateLedger::from_entries(entries);
        assert_eq!(restored.entries(), ledger.entries());
    }

    #[test]
    fn a_snapshot_can_be_built_by_hand_for_tests() {
        let snapshot = RateSnapshot::new().with("r1", 4);
        assert_eq!(snapshot.count("r1"), 4);
        assert_eq!(snapshot.count("r2"), 0);
    }
}
