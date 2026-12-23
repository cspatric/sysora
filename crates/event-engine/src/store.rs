use std::collections::HashMap;
use std::num::NonZeroUsize;
use std::time::Duration;

use sysora_telemetry::{GapReason, Sample, SeriesKey, Timestamp};

use crate::owners::Owners;
use crate::{OwnerUsage, Point, PushOutcome, Quotas, Series, TierConfig, TierError, TierStore};

const DEFAULT_CAPACITY: NonZeroUsize = match NonZeroUsize::new(360) {
    Some(capacity) => capacity,
    None => NonZeroUsize::MIN,
};

const STALE_PERIODS: u32 = 3;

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
    OwnerQuota,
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
    pub rejected_by_owner_quota: u64,
    pub owners_not_tracked: u64,
}

#[derive(Debug)]
struct Slot {
    series: Series,
    owner: Option<usize>,
}

#[derive(Debug)]
pub struct SeriesStore {
    limits: StoreLimits,
    series: HashMap<SeriesKey, Slot>,
    owners: Owners,
    totals: StoreTotals,
    tiers: Option<TierStore>,
}

impl SeriesStore {
    pub fn new(limits: StoreLimits) -> Self {
        Self {
            limits,
            series: HashMap::new(),
            owners: Owners::default(),
            totals: StoreTotals::default(),
            tiers: None,
        }
    }

    pub fn with_tiers(mut self, config: TierConfig) -> Result<Self, TierError> {
        self.tiers = Some(TierStore::new(config)?);
        Ok(self)
    }

    pub fn tiers(&self) -> Option<&TierStore> {
        self.tiers.as_ref()
    }

    pub fn tiers_mut(&mut self) -> Option<&mut TierStore> {
        self.tiers.as_mut()
    }

    #[must_use]
    pub fn with_quotas(mut self, quotas: Quotas) -> Self {
        self.owners.set_quotas(quotas);
        self
    }

    pub fn set_quotas(&mut self, quotas: Quotas) {
        self.owners.set_quotas(quotas);
    }

    pub fn quotas(&self) -> &Quotas {
        self.owners.quotas()
    }

    pub fn ingest(&mut self, samples: &[Sample]) -> IngestReport {
        self.ingest_for(None, samples)
    }

    pub fn ingest_owned(&mut self, owner: &str, samples: &[Sample]) -> IngestReport {
        self.ingest_for(Some(owner), samples)
    }

    fn ingest_for(&mut self, owner: Option<&str>, samples: &[Sample]) -> IngestReport {
        let mut report = IngestReport::default();
        for sample in samples {
            match self.ingest_as(owner, sample) {
                IngestOutcome::Accepted => report.accepted += 1,
                _ => report.rejected += 1,
            }
        }
        report
    }

    pub fn ingest_one(&mut self, sample: &Sample) -> IngestOutcome {
        self.ingest_as(None, sample)
    }

    pub fn ingest_one_owned(&mut self, owner: &str, sample: &Sample) -> IngestOutcome {
        self.ingest_as(Some(owner), sample)
    }

    fn ingest_as(&mut self, owner: Option<&str>, sample: &Sample) -> IngestOutcome {
        let key = sample.key();
        let point = Point { at: sample.at, value: sample.value };
        if let Some(slot) = self.series.get_mut(&key) {
            let before = slot.series.interruptions();
            let outcome = slot.series.push(point);
            self.totals.interruptions += slot.series.interruptions() - before;
            if outcome == PushOutcome::Accepted
                && let Some(tiers) = &mut self.tiers
            {
                tiers.record(&key, point);
            }
            return record(outcome, &mut self.totals);
        }
        if self.series.len() >= self.limits.max_series {
            self.totals.rejected_by_series_limit += 1;
            return IngestOutcome::SeriesLimit;
        }
        let owner = owner.and_then(|name| self.owners.id(name));
        if let Some(id) = owner
            && !self.owners.admits(id)
        {
            self.totals.rejected_by_owner_quota += 1;
            return IngestOutcome::OwnerQuota;
        }
        let mut series = Series::new(self.limits.capacity_per_series);
        if let Some(id) = owner {
            series.set_period(self.owners.period(id));
        }
        let outcome = record(series.push(point), &mut self.totals);
        if outcome == IngestOutcome::Accepted {
            if let Some(id) = owner {
                self.owners.gained(id);
            }
            if let Some(tiers) = &mut self.tiers {
                tiers.record(&key, point);
            }
            self.series.insert(key, Slot { series, owner });
        }
        outcome
    }

    pub fn set_owner_period(&mut self, owner: &str, period: Duration) {
        let Some(id) = self.owners.id(owner) else {
            return;
        };
        self.owners.set_period(id, period);
        for slot in self.series.values_mut().filter(|slot| slot.owner == Some(id)) {
            slot.series.set_period(period);
        }
    }

    pub fn owner_usage(&self) -> Vec<OwnerUsage> {
        self.owners.usage()
    }

    pub fn interrupt(&mut self, key: &SeriesKey, at: Timestamp, reason: GapReason) -> bool {
        let Some(slot) = self.series.get_mut(key) else {
            return false;
        };
        slot.series.interrupt(at, reason);
        self.totals.interruptions += 1;
        true
    }

    pub fn get(&self, key: &SeriesKey) -> Option<&Series> {
        self.series.get(key).map(|slot| &slot.series)
    }

    pub fn latest_value(&self, key: &SeriesKey) -> Option<f64> {
        self.get(key)?.latest().map(|point| point.value)
    }

    pub fn iter(&self) -> impl Iterator<Item = (&SeriesKey, &Series)> {
        self.series.iter().map(|(key, slot)| (key, &slot.series))
    }

    pub fn by_name<'a>(
        &'a self,
        name: &'a str,
    ) -> impl Iterator<Item = (&'a SeriesKey, &'a Series)> + 'a {
        self.iter().filter(move |(key, _)| key.name() == name)
    }

    pub fn len(&self) -> usize {
        self.series.len()
    }

    pub fn is_empty(&self) -> bool {
        self.series.is_empty()
    }

    pub fn totals(&self) -> StoreTotals {
        StoreTotals { owners_not_tracked: self.owners.overflowed(), ..self.totals }
    }

    pub fn limits(&self) -> StoreLimits {
        self.limits
    }

    pub fn evict_stale(&mut self, now: Timestamp, ttl: Duration) -> usize {
        let before = self.series.len();
        self.series.retain(|_, slot| {
            let allowed = ttl.max(slot.series.period().saturating_mul(STALE_PERIODS));
            slot.series.latest().is_none_or(|point| now.duration_since(point.at) <= allowed)
        });
        let removed = before - self.series.len();
        if removed > 0 {
            self.owners.recount(self.series.values().filter_map(|slot| slot.owner));
        }
        removed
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

    use sysora_telemetry::{GapReason, Labels, Metric, Sample, SeriesKey, Timestamp, Unit};

    use super::{IngestOutcome, SeriesStore, StoreLimits};
    use crate::{Freshness, Observed, Quotas, Unavailable};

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

    fn labeled(mount: &str, seconds: u64) -> Sample {
        Sample::new(&FREE, 1.0, Timestamp::from_unix_millis(seconds * 1_000))
            .labeled(Labels::single("mount", mount.to_owned()))
    }

    #[test]
    fn owned_series_are_counted_against_their_owner() {
        let mut store = SeriesStore::new(limits(8, 100));
        store.ingest_owned("filesystem", &[labeled("/", 1), labeled("/var", 1)]);
        store.ingest_owned("network", &[labeled("/data", 1)]);
        let usage = store.owner_usage();
        assert_eq!((usage[0].name.as_str(), usage[0].series), ("filesystem", 2));
        assert_eq!((usage[1].name.as_str(), usage[1].series), ("network", 1));
    }

    #[test]
    fn an_owner_cannot_take_more_series_than_its_quota_and_the_others_are_not_starved() {
        let mut store = SeriesStore::new(limits(8, 100)).with_quotas(Quotas::per_owner(2));
        let flood: Vec<Sample> = (0..10).map(|index| labeled(&format!("/m{index}"), 1)).collect();
        let report = store.ingest_owned("filesystem", &flood);
        assert_eq!((report.accepted, report.rejected), (2, 8));
        assert_eq!(store.ingest_one_owned("network", &labeled("/n", 1)), IngestOutcome::Accepted);
        assert_eq!(store.len(), 3);
        assert_eq!(store.totals().rejected_by_owner_quota, 8);
        let usage = store.owner_usage();
        assert_eq!((usage[0].limit, usage[0].rejected), (Some(2), 8));
        assert_eq!((usage[1].limit, usage[1].rejected), (Some(2), 0));
    }

    #[test]
    fn a_quota_refusal_is_reported_as_its_own_outcome_and_not_as_the_global_limit() {
        let mut store = SeriesStore::new(limits(8, 100)).with_quotas(Quotas::per_owner(1));
        assert_eq!(store.ingest_one_owned("disk", &labeled("/a", 1)), IngestOutcome::Accepted);
        assert_eq!(store.ingest_one_owned("disk", &labeled("/b", 1)), IngestOutcome::OwnerQuota);
        assert_eq!(store.totals().rejected_by_series_limit, 0);
    }

    #[test]
    fn a_series_that_exists_keeps_accepting_samples_at_its_owners_quota() {
        let mut store = SeriesStore::new(limits(8, 100)).with_quotas(Quotas::per_owner(1));
        store.ingest_one_owned("disk", &labeled("/a", 1));
        assert_eq!(store.ingest_one_owned("disk", &labeled("/a", 2)), IngestOutcome::Accepted);
        assert_eq!(store.get(&key("/a")).unwrap().len(), 2);
    }

    #[test]
    fn the_global_limit_still_applies_to_owned_series() {
        let mut store = SeriesStore::new(limits(8, 1));
        assert_eq!(store.ingest_one_owned("disk", &labeled("/a", 1)), IngestOutcome::Accepted);
        assert_eq!(store.ingest_one_owned("net", &labeled("/b", 1)), IngestOutcome::SeriesLimit);
    }

    #[test]
    fn unowned_samples_are_never_limited_by_a_quota() {
        let mut store = SeriesStore::new(limits(8, 100)).with_quotas(Quotas::per_owner(1));
        let report = store.ingest(&[labeled("/a", 1), labeled("/b", 1), labeled("/c", 1)]);
        assert_eq!(report.accepted, 3);
        assert_eq!(store.owner_usage(), []);
    }

    #[test]
    fn a_named_quota_replaces_the_default_for_one_owner() {
        let quotas = Quotas::per_owner(5).with_owner("cgroup", 1);
        let mut store = SeriesStore::new(limits(8, 100)).with_quotas(quotas);
        let many: Vec<Sample> = (0..3).map(|index| labeled(&format!("/c{index}"), 1)).collect();
        assert_eq!(store.ingest_owned("cgroup", &many).accepted, 1);
        assert_eq!(store.ingest_owned("disk", &many).accepted, 3);
    }

    #[test]
    fn evicting_a_series_gives_its_slot_back_to_the_owner() {
        let mut store = SeriesStore::new(limits(8, 100)).with_quotas(Quotas::per_owner(1));
        store.ingest_one_owned("filesystem", &labeled("/gone", 1));
        assert_eq!(
            store.ingest_one_owned("filesystem", &labeled("/new", 500)),
            IngestOutcome::OwnerQuota
        );
        store.evict_stale(Timestamp::from_unix_millis(500_000), Duration::from_secs(60));
        assert_eq!(store.owner_usage()[0].series, 0);
        assert_eq!(
            store.ingest_one_owned("filesystem", &labeled("/new", 500)),
            IngestOutcome::Accepted
        );
    }

    #[test]
    fn a_failed_first_sample_does_not_use_up_a_slot_of_the_quota() {
        let mut store = SeriesStore::new(limits(8, 100)).with_quotas(Quotas::per_owner(1));
        let invalid = Sample::new(&FREE, f64::NAN, Timestamp::from_unix_millis(1_000))
            .labeled(Labels::single("mount", "/bad"));
        assert_eq!(store.ingest_one_owned("disk", &invalid), IngestOutcome::NotFinite);
        assert_eq!(store.ingest_one_owned("disk", &labeled("/a", 1)), IngestOutcome::Accepted);
    }

    #[test]
    fn the_period_of_an_owner_reaches_its_series_old_and_new() {
        let mut store = SeriesStore::new(limits(8, 100));
        store.ingest_one_owned("filesystem", &labeled("/", 1));
        store.set_owner_period("filesystem", Duration::from_secs(60));
        assert_eq!(store.get(&key("/")).unwrap().period(), Duration::from_secs(60));
        store.ingest_one_owned("filesystem", &labeled("/var", 1));
        assert_eq!(store.get(&key("/var")).unwrap().period(), Duration::from_secs(60));
        assert_eq!(store.owner_usage()[0].period, Duration::from_secs(60));
    }

    #[test]
    fn a_slow_source_is_not_stale_between_two_of_its_points() {
        let mut store = SeriesStore::new(limits(8, 100));
        for second in [0, 60, 120] {
            store.ingest_one_owned("filesystem", &labeled("/", second));
        }
        let at = |seconds: u64| {
            Freshness::new(Timestamp::from_unix_millis(seconds * 1_000), Duration::from_secs(15))
        };
        let series = store.get(&key("/")).unwrap();
        assert_eq!(
            series.observe_last(8, 3, at(170)),
            Observed::Unavailable(Unavailable::Stale {
                since: Timestamp::from_unix_millis(120_000)
            })
        );
        store.set_owner_period("filesystem", Duration::from_secs(60));
        let series = store.get(&key("/")).unwrap();
        assert!(series.observe_last(8, 3, at(170)).is_ready());
        assert!(!series.observe_last(8, 3, at(300)).is_ready());
    }

    #[test]
    fn a_slow_source_is_not_evicted_between_two_of_its_points() {
        let mut store = SeriesStore::new(limits(8, 100));
        store.ingest_one_owned("filesystem", &labeled("/", 0));
        store.set_owner_period("filesystem", Duration::from_secs(600));
        let removed =
            store.evict_stale(Timestamp::from_unix_millis(1_000_000), Duration::from_secs(600));
        assert_eq!(removed, 0);
        let removed =
            store.evict_stale(Timestamp::from_unix_millis(2_000_000), Duration::from_secs(600));
        assert_eq!(removed, 1);
    }

    #[test]
    fn the_default_behaviour_without_owners_is_unchanged() {
        let mut store = SeriesStore::new(limits(8, 100));
        store.ingest(&[labeled("/", 1)]);
        assert_eq!(store.get(&key("/")).unwrap().period(), Duration::ZERO);
        assert_eq!(store.quotas().limit_for("anything"), None);
        let totals = store.totals();
        assert_eq!((totals.rejected_by_owner_quota, totals.owners_not_tracked), (0, 0));
    }

    fn tiered(metric: &str) -> SeriesStore {
        let config = crate::TierConfig {
            metrics: [metric.to_owned()].into_iter().collect(),
            ..crate::TierConfig::default()
        };
        SeriesStore::new(limits(8, 100)).with_tiers(config).unwrap()
    }

    #[test]
    fn accepted_samples_of_a_tiered_metric_reach_the_tiers() {
        let mut store = tiered("fs.avail_bytes");
        store.ingest(&[labeled("/", 5), labeled("/", 65), labeled("/", 70)]);
        let tiers = store.tiers().unwrap();
        let buckets = tiers.buckets(&key("/"), 0);
        assert_eq!(buckets.len(), 2);
        assert_eq!(buckets[1].count, 2);
    }

    #[test]
    fn rejected_samples_never_reach_the_tiers() {
        let mut store = tiered("fs.avail_bytes");
        store.ingest_one(&labeled("/", 100));
        store.ingest_one(&labeled("/", 100));
        let out_of_order = Sample::new(&FREE, 1.0, Timestamp::from_unix_millis(99_500))
            .labeled(Labels::single("mount", "/"));
        assert_eq!(store.ingest_one(&out_of_order), IngestOutcome::OutOfOrder);
        let invalid = Sample::new(&FREE, f64::NAN, Timestamp::from_unix_millis(110_000))
            .labeled(Labels::single("mount", "/"));
        assert_eq!(store.ingest_one(&invalid), IngestOutcome::NotFinite);
        let buckets = store.tiers().unwrap().buckets(&key("/"), 0);
        assert_eq!(buckets.iter().map(|bucket| bucket.count).sum::<u32>(), 2);
    }

    #[test]
    fn a_refused_new_series_is_not_tiered() {
        let config = crate::TierConfig {
            metrics: ["fs.avail_bytes".to_owned()].into_iter().collect(),
            ..crate::TierConfig::default()
        };
        let mut store = SeriesStore::new(limits(8, 1)).with_tiers(config).unwrap();
        store.ingest_one(&labeled("/", 1));
        assert_eq!(store.ingest_one(&labeled("/var", 1)), IngestOutcome::SeriesLimit);
        assert_eq!(store.tiers().unwrap().series_count(), 1);
    }

    #[test]
    fn a_store_without_tiers_has_none_and_a_bad_tier_configuration_is_refused() {
        assert!(SeriesStore::new(limits(8, 8)).tiers().is_none());
        let bad = crate::TierConfig { max_series: 0, ..crate::TierConfig::default() };
        assert!(SeriesStore::new(limits(8, 8)).with_tiers(bad).is_err());
    }

    #[test]
    fn the_tiers_keep_history_that_the_raw_ring_has_already_dropped() {
        let mut store = tiered("fs.avail_bytes");
        for minute in 0..100_u64 {
            store.ingest_one(&labeled("/", minute * 60));
        }
        assert_eq!(store.get(&key("/")).unwrap().len(), 8);
        assert_eq!(store.tiers().unwrap().buckets(&key("/"), 0).len(), 100);
    }

    #[test]
    fn the_default_limits_are_bounded() {
        let defaults = StoreLimits::default();
        assert_eq!(defaults.capacity_per_series.get(), 360);
        assert_eq!(defaults.max_series, 4096);
    }
}
