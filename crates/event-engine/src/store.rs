use std::collections::HashMap;
use std::num::NonZeroUsize;
use std::time::Duration;

use sysora_telemetry::{Sample, SeriesKey, Timestamp};

use crate::{GapReason, Point, PushOutcome, Series};

const DEFAULT_CAPACITY: NonZeroUsize = match NonZeroUsize::new(360) {
    Some(capacity) => capacity,
    None => NonZeroUsize::MIN,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StoreLimits {
    pub capacity_per_series: NonZeroUsize,
    pub max_series: usize,
}

impl Default for StoreLimits {
    fn default() -> Self {
        Self { capacity_per_series: DEFAULT_CAPACITY, max_series: 4096 }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IngestOutcome {
    Accepted,
    NotFinite,
    OutOfOrder,
    SeriesLimit,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct IngestReport {
    pub accepted: usize,
    pub rejected: usize,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct StoreTotals {
    pub rejected_by_series_limit: u64,
    pub rejected_not_finite: u64,
    pub rejected_out_of_order: u64,
    pub interruptions: u64,
}

#[derive(Debug)]
pub struct SeriesStore {
    limits: StoreLimits,
    series: HashMap<SeriesKey, Series>,
    totals: StoreTotals,
}

impl SeriesStore {
    pub fn new(limits: StoreLimits) -> Self {
        Self { limits, series: HashMap::new(), totals: StoreTotals::default() }
    }

    pub fn ingest(&mut self, samples: &[Sample]) -> IngestReport {
        let mut report = IngestReport::default();
        for sample in samples {
            match self.ingest_one(sample) {
                IngestOutcome::Accepted => report.accepted += 1,
                _ => report.rejected += 1,
            }
        }
        report
    }

    pub fn ingest_one(&mut self, sample: &Sample) -> IngestOutcome {
        let key = sample.key();
        let point = Point { at: sample.at, value: sample.value };
        if let Some(series) = self.series.get_mut(&key) {
            let before = series.interruptions();
            let outcome = series.push(point);
            self.totals.interruptions += series.interruptions() - before;
            return record(outcome, &mut self.totals);
        }
        if self.series.len() >= self.limits.max_series {
            self.totals.rejected_by_series_limit += 1;
            return IngestOutcome::SeriesLimit;
        }
        let mut series = Series::new(self.limits.capacity_per_series);
        let outcome = record(series.push(point), &mut self.totals);
        if outcome == IngestOutcome::Accepted {
            self.series.insert(key, series);
        }
        outcome
    }

    pub fn interrupt(&mut self, key: &SeriesKey, at: Timestamp, reason: GapReason) -> bool {
        let Some(series) = self.series.get_mut(key) else {
            return false;
        };
        series.interrupt(at, reason);
        self.totals.interruptions += 1;
        true
    }

    pub fn get(&self, key: &SeriesKey) -> Option<&Series> {
        self.series.get(key)
    }

    pub fn latest_value(&self, key: &SeriesKey) -> Option<f64> {
        self.get(key)?.latest().map(|point| point.value)
    }

    pub fn iter(&self) -> impl Iterator<Item = (&SeriesKey, &Series)> {
        self.series.iter()
    }

    pub fn by_name<'a>(
        &'a self,
        name: &'a str,
    ) -> impl Iterator<Item = (&'a SeriesKey, &'a Series)> + 'a {
        self.series.iter().filter(move |(key, _)| key.name() == name)
    }

    pub fn len(&self) -> usize {
        self.series.len()
    }

    pub fn is_empty(&self) -> bool {
        self.series.is_empty()
    }

    pub fn totals(&self) -> StoreTotals {
        self.totals
    }

    pub fn limits(&self) -> StoreLimits {
        self.limits
    }

    pub fn evict_stale(&mut self, now: Timestamp, ttl: Duration) -> usize {
        let before = self.series.len();
        self.series.retain(|_, series| {
            series.latest().is_none_or(|point| now.duration_since(point.at) <= ttl)
        });
        before - self.series.len()
    }
}

fn record(outcome: PushOutcome, totals: &mut StoreTotals) -> IngestOutcome {
    match outcome {
        PushOutcome::Accepted => IngestOutcome::Accepted,
        PushOutcome::NotFinite => {
            totals.rejected_not_finite += 1;
            IngestOutcome::NotFinite
        }
        PushOutcome::OutOfOrder => {
            totals.rejected_out_of_order += 1;
            IngestOutcome::OutOfOrder
        }
    }
}

#[cfg(test)]
mod tests {
    use std::num::NonZeroUsize;
    use std::time::Duration;

    use sysora_telemetry::{Labels, Metric, Sample, SeriesKey, Timestamp, Unit};

    use super::{IngestOutcome, SeriesStore, StoreLimits};
    use crate::GapReason;

    const FREE: Metric = Metric::gauge("fs.avail_bytes", Unit::Bytes);

    fn limits(capacity: usize, max_series: usize) -> StoreLimits {
        StoreLimits { capacity_per_series: NonZeroUsize::new(capacity).unwrap(), max_series }
    }

    fn sample(mount: &'static str, seconds: u64, value: f64) -> Sample {
        Sample::new(&FREE, value, Timestamp::from_unix_millis(seconds * 1_000))
            .labeled(Labels::single("mount", mount))
    }

    fn key(mount: &'static str) -> SeriesKey {
        SeriesKey::new("fs.avail_bytes", Labels::single("mount", mount))
    }

    #[test]
    fn groups_samples_by_series_key() {
        let mut store = SeriesStore::new(limits(8, 8));
        let report =
            store.ingest(&[sample("/", 1, 10.0), sample("/var", 1, 20.0), sample("/", 2, 11.0)]);
        assert_eq!(report.accepted, 3);
        assert_eq!(store.len(), 2);
        assert_eq!(store.get(&key("/")).unwrap().len(), 2);
        assert_eq!(store.latest_value(&key("/var")), Some(20.0));
    }

    #[test]
    fn interrupting_a_known_series_is_counted_and_an_unknown_one_is_not() {
        let mut store = SeriesStore::new(limits(8, 8));
        store.ingest_one(&sample("/", 1, 1.0));
        let at = Timestamp::from_unix_millis(2_000);
        assert!(store.interrupt(&key("/"), at, GapReason::CounterReset));
        assert!(!store.interrupt(&key("/var"), at, GapReason::CounterReset));
        assert_eq!(store.totals().interruptions, 1);
        assert_eq!(store.get(&key("/")).unwrap().interruptions(), 1);
    }

    #[test]
    fn a_clock_step_is_accepted_and_counted_as_an_interruption() {
        let mut store = SeriesStore::new(limits(8, 8));
        store.ingest_one(&sample("/", 7_200, 1.0));
        assert_eq!(store.ingest_one(&sample("/", 3_600, 2.0)), IngestOutcome::Accepted);
        assert_eq!(store.totals().interruptions, 1);
        assert_eq!(store.totals().rejected_out_of_order, 0);
        assert_eq!(store.latest_value(&key("/")), Some(2.0));
    }

    #[test]
    fn rejects_new_series_beyond_the_limit_and_counts_them() {
        let mut store = SeriesStore::new(limits(8, 1));
        assert_eq!(store.ingest_one(&sample("/", 1, 1.0)), IngestOutcome::Accepted);
        assert_eq!(store.ingest_one(&sample("/var", 1, 1.0)), IngestOutcome::SeriesLimit);
        assert_eq!(store.len(), 1);
        assert_eq!(store.totals().rejected_by_series_limit, 1);
    }

    #[test]
    fn existing_series_keep_accepting_samples_at_the_limit() {
        let mut store = SeriesStore::new(limits(8, 1));
        store.ingest_one(&sample("/", 1, 1.0));
        assert_eq!(store.ingest_one(&sample("/", 2, 2.0)), IngestOutcome::Accepted);
    }

    #[test]
    fn rejects_and_counts_invalid_values() {
        let mut store = SeriesStore::new(limits(8, 8));
        assert_eq!(store.ingest_one(&sample("/", 1, f64::NAN)), IngestOutcome::NotFinite);
        assert!(store.is_empty());
        store.ingest_one(&sample("/", 5, 1.0));
        assert_eq!(store.ingest_one(&sample("/", 4, 1.0)), IngestOutcome::OutOfOrder);
        let totals = store.totals();
        assert_eq!(totals.rejected_not_finite, 1);
        assert_eq!(totals.rejected_out_of_order, 1);
    }

    #[test]
    fn by_name_lists_every_label_set() {
        let mut store = SeriesStore::new(limits(8, 8));
        store.ingest(&[sample("/", 1, 1.0), sample("/var", 1, 1.0)]);
        assert_eq!(store.by_name("fs.avail_bytes").count(), 2);
        assert_eq!(store.by_name("fs.size_bytes").count(), 0);
    }

    #[test]
    fn evicts_series_that_stopped_reporting() {
        let mut store = SeriesStore::new(limits(8, 8));
        store.ingest(&[sample("/", 1, 1.0), sample("/var", 100, 1.0)]);
        let removed =
            store.evict_stale(Timestamp::from_unix_millis(110_000), Duration::from_secs(60));
        assert_eq!(removed, 1);
        assert!(store.get(&key("/")).is_none());
        assert!(store.get(&key("/var")).is_some());
    }

    #[test]
    fn the_default_limits_are_bounded() {
        let defaults = StoreLimits::default();
        assert_eq!(defaults.capacity_per_series.get(), 360);
        assert_eq!(defaults.max_series, 4096);
    }
}
