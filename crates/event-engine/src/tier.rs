use std::collections::{BTreeSet, HashMap};
use std::num::NonZeroUsize;

use sysora_telemetry::{SeriesKey, Timestamp, count_as_f64};
use thiserror::Error;

use crate::{Point, RingBuffer, Window};

pub const MAX_TIERS: usize = 4;
pub const BUCKET_BYTES: usize = 32;
pub const MAX_DECLARED_BYTES: usize = 64 * 1024 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TierSpec {
    pub width_seconds: u32,
    pub capacity: usize,
}

impl TierSpec {
    pub const MINUTE: Self = Self { width_seconds: 60, capacity: 1_440 };
    pub const TEN_MINUTES: Self = Self { width_seconds: 600, capacity: 1_008 };

    pub const fn bytes(&self) -> usize {
        self.capacity.saturating_mul(BUCKET_BYTES)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TierConfig {
    pub specs: Vec<TierSpec>,
    pub metrics: BTreeSet<String>,
    pub max_series: usize,
}

impl Default for TierConfig {
    fn default() -> Self {
        Self {
            specs: vec![TierSpec::MINUTE, TierSpec::TEN_MINUTES],
            metrics: BTreeSet::new(),
            max_series: 64,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Error)]
pub enum TierError {
    #[error("a tier set needs at least one resolution")]
    NoTiers,
    #[error("at most {MAX_TIERS} resolutions are supported")]
    TooManyTiers,
    #[error("a resolution needs a width of at least one second and room for at least one bucket")]
    EmptyTier,
    #[error("the widths of the resolutions must grow from the finest to the coarsest")]
    UnorderedTiers,
    #[error("the tiers hold no series, `max_series` must be at least 1")]
    NoSeries,
    #[error("the tiers would reserve {bytes} bytes, the most allowed is {limit}")]
    TooLarge { bytes: usize, limit: usize },
    #[error("the bucket of series {series} at resolution {width_seconds} s is invalid: {reason}")]
    InvalidBucket { series: String, width_seconds: u32, reason: &'static str },
    #[error("the series {series} does not cover the {expected} resolutions of this tier set")]
    WrongResolutions { series: String, expected: usize },
}

impl TierConfig {
    pub fn validate(&self) -> Result<(), TierError> {
        if self.specs.is_empty() {
            return Err(TierError::NoTiers);
        }
        if self.specs.len() > MAX_TIERS {
            return Err(TierError::TooManyTiers);
        }
        if self.specs.iter().any(|spec| spec.width_seconds == 0 || spec.capacity == 0) {
            return Err(TierError::EmptyTier);
        }
        if self.specs.windows(2).any(|pair| pair[0].width_seconds >= pair[1].width_seconds) {
            return Err(TierError::UnorderedTiers);
        }
        if self.max_series == 0 {
            return Err(TierError::NoSeries);
        }
        let bytes = self.declared_bytes();
        if bytes > MAX_DECLARED_BYTES {
            return Err(TierError::TooLarge { bytes, limit: MAX_DECLARED_BYTES });
        }
        Ok(())
    }

    pub fn declared_bytes(&self) -> usize {
        let per_series =
            self.specs.iter().fold(0_usize, |total, spec| total.saturating_add(spec.bytes()));
        per_series.saturating_mul(self.max_series)
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Bucket {
    pub start: Timestamp,
    pub width_seconds: u32,
    pub min: f64,
    pub max: f64,
    pub sum: f64,
    pub count: u32,
}

impl Bucket {
    pub fn mean(&self) -> f64 {
        self.sum / f64::from(self.count.max(1))
    }

    pub fn midpoint(&self) -> Timestamp {
        let half = u64::from(self.width_seconds) * 500;
        Timestamp::from_unix_millis(self.start.as_unix_millis().saturating_add(half))
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Cell {
    index: u32,
    count: u32,
    min: f64,
    max: f64,
    sum: f64,
}

impl Cell {
    fn new(index: u32, value: f64) -> Self {
        Self { index, count: 1, min: value, max: value, sum: value }
    }

    fn merge(&mut self, value: f64) {
        self.count = self.count.saturating_add(1);
        self.min = self.min.min(value);
        self.max = self.max.max(value);
        self.sum += value;
    }

    fn bucket(&self, width_seconds: u32) -> Bucket {
        let start = u64::from(self.index) * u64::from(width_seconds) * 1_000;
        Bucket {
            start: Timestamp::from_unix_millis(start),
            width_seconds,
            min: self.min,
            max: self.max,
            sum: self.sum,
            count: self.count,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TierOutcome {
    Recorded,
    NotTracked,
    SeriesLimit,
    Late,
    OutOfRange,
    Suspended,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TierTotals {
    pub rejected_series: u64,
    pub late_points: u64,
    pub out_of_range: u64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct SeriesTiers {
    pub key: SeriesKey,
    pub tiers: Vec<Vec<Bucket>>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Imported {
    pub series: usize,
    pub buckets: usize,
    pub skipped: usize,
}

#[derive(Debug)]
struct TierSeries {
    rings: Vec<RingBuffer<Cell>>,
}

impl TierSeries {
    fn new(specs: &[TierSpec]) -> Self {
        let rings = specs.iter().map(|spec| RingBuffer::reserved(capacity_of(spec))).collect();
        Self { rings }
    }

    fn record(&mut self, specs: &[TierSpec], point: Point) -> TierOutcome {
        let mut outcome = TierOutcome::Recorded;
        for (position, (ring, spec)) in self.rings.iter_mut().zip(specs).enumerate() {
            let Some(index) = bucket_index(point.at, spec) else {
                return TierOutcome::OutOfRange;
            };
            match ring.latest().map(|cell| cell.index) {
                Some(latest) if index < latest => {
                    if position == 0 {
                        outcome = TierOutcome::Late;
                    }
                }
                Some(latest) if index == latest => {
                    if let Some(cell) = ring.latest_mut() {
                        cell.merge(point.value);
                    }
                }
                _ => {
                    ring.push(Cell::new(index, point.value));
                }
            }
        }
        outcome
    }
}

fn capacity_of(spec: &TierSpec) -> NonZeroUsize {
    NonZeroUsize::new(spec.capacity).unwrap_or(NonZeroUsize::MIN)
}

fn bucket_index(at: Timestamp, spec: &TierSpec) -> Option<u32> {
    let seconds = at.as_unix_millis() / 1_000;
    u32::try_from(seconds / u64::from(spec.width_seconds.max(1))).ok()
}

#[derive(Debug)]
pub struct TierStore {
    config: TierConfig,
    series: HashMap<SeriesKey, TierSeries>,
    totals: TierTotals,
    suspended: bool,
}

impl TierStore {
    pub fn new(config: TierConfig) -> Result<Self, TierError> {
        config.validate()?;
        Ok(Self { config, series: HashMap::new(), totals: TierTotals::default(), suspended: false })
    }

    pub fn config(&self) -> &TierConfig {
        &self.config
    }

    pub fn specs(&self) -> &[TierSpec] {
        &self.config.specs
    }

    pub fn tracks(&self, name: &str) -> bool {
        self.config.metrics.contains(name)
    }

    pub fn track(&mut self, name: &str) -> bool {
        self.config.metrics.insert(name.to_owned())
    }

    pub fn record(&mut self, key: &SeriesKey, point: Point) -> TierOutcome {
        if !self.tracks(key.name()) {
            return TierOutcome::NotTracked;
        }
        if self.suspended {
            return TierOutcome::Suspended;
        }
        let existing =
            self.series.get_mut(key).map(|series| series.record(&self.config.specs, point));
        let outcome = if let Some(outcome) = existing {
            outcome
        } else {
            if self.series.len() >= self.config.max_series {
                self.totals.rejected_series += 1;
                return TierOutcome::SeriesLimit;
            }
            let mut series = TierSeries::new(&self.config.specs);
            let outcome = series.record(&self.config.specs, point);
            self.series.insert(key.clone(), series);
            outcome
        };
        match outcome {
            TierOutcome::Late => self.totals.late_points += 1,
            TierOutcome::OutOfRange => self.totals.out_of_range += 1,
            _ => {}
        }
        outcome
    }

    pub fn buckets(&self, key: &SeriesKey, tier: usize) -> Vec<Bucket> {
        let (Some(series), Some(spec)) = (self.series.get(key), self.config.specs.get(tier)) else {
            return Vec::new();
        };
        series.rings[tier].iter().map(|cell| cell.bucket(spec.width_seconds)).collect()
    }

    pub fn window(&self, key: &SeriesKey, tier: usize, count: usize) -> Option<Window> {
        let buckets = self.buckets(key, tier);
        if buckets.is_empty() {
            return None;
        }
        let skip = buckets.len().saturating_sub(count);
        let points = buckets
            .iter()
            .skip(skip)
            .map(|bucket| Point { at: bucket.midpoint(), value: bucket.mean() })
            .collect();
        Some(Window::new(points))
    }

    pub fn series_count(&self) -> usize {
        self.series.len()
    }

    pub fn bucket_count(&self) -> usize {
        self.series.values().flat_map(|series| series.rings.iter()).map(RingBuffer::len).sum()
    }

    pub fn used_bytes(&self) -> usize {
        self.series
            .values()
            .flat_map(|series| series.rings.iter())
            .map(|ring| ring.capacity() * BUCKET_BYTES)
            .sum()
    }

    pub fn declared_bytes(&self) -> usize {
        self.config.declared_bytes()
    }

    pub fn totals(&self) -> TierTotals {
        self.totals
    }

    pub fn is_suspended(&self) -> bool {
        self.suspended
    }

    pub fn suspend(&mut self) {
        self.suspended = true;
        self.series.clear();
    }

    pub fn resume(&mut self) {
        self.suspended = false;
    }

    pub fn export(&self) -> Vec<SeriesTiers> {
        let mut series: Vec<SeriesTiers> = self
            .series
            .keys()
            .map(|key| SeriesTiers {
                key: key.clone(),
                tiers: (0..self.config.specs.len()).map(|tier| self.buckets(key, tier)).collect(),
            })
            .collect();
        series.sort_by_key(|entry| entry.key.to_string());
        series
    }

    pub fn import(&mut self, imported: Vec<SeriesTiers>) -> Result<Imported, TierError> {
        let mut staged: Vec<(SeriesKey, TierSeries)> = Vec::new();
        let mut report = Imported::default();
        for entry in imported {
            let name = entry.key.to_string();
            if entry.tiers.len() != self.config.specs.len() {
                return Err(TierError::WrongResolutions {
                    series: name,
                    expected: self.config.specs.len(),
                });
            }
            if !self.tracks(entry.key.name()) || self.series.contains_key(&entry.key) {
                report.skipped += 1;
                continue;
            }
            if self.series.len() + staged.len() >= self.config.max_series {
                report.skipped += 1;
                continue;
            }
            let mut series = TierSeries::new(&self.config.specs);
            for (tier, (buckets, spec)) in entry.tiers.iter().zip(&self.config.specs).enumerate() {
                let mut previous: Option<u32> = None;
                for bucket in buckets {
                    let cell = checked_cell(bucket, spec, previous, &name)?;
                    previous = Some(cell.index);
                    series.rings[tier].push(cell);
                    report.buckets += 1;
                }
            }
            report.series += 1;
            staged.push((entry.key, series));
        }
        self.series.extend(staged);
        Ok(report)
    }
}

fn checked_cell(
    bucket: &Bucket,
    spec: &TierSpec,
    previous: Option<u32>,
    series: &str,
) -> Result<Cell, TierError> {
    let invalid = |reason: &'static str| TierError::InvalidBucket {
        series: series.to_owned(),
        width_seconds: spec.width_seconds,
        reason,
    };
    if bucket.width_seconds != spec.width_seconds {
        return Err(invalid("the width does not match the resolution"));
    }
    let Some(index) = bucket_index(bucket.start, spec) else {
        return Err(invalid("the start is out of range"));
    };
    let aligned = u64::from(index) * u64::from(spec.width_seconds) * 1_000;
    if aligned != bucket.start.as_unix_millis() {
        return Err(invalid("the start is not aligned to the width"));
    }
    if previous.is_some_and(|before| index <= before) {
        return Err(invalid("the buckets are not in increasing order"));
    }
    if bucket.count == 0 {
        return Err(invalid("the bucket holds no points"));
    }
    if !(bucket.min.is_finite() && bucket.max.is_finite() && bucket.sum.is_finite()) {
        return Err(invalid("a value is not finite"));
    }
    if bucket.min > bucket.max {
        return Err(invalid("the minimum is above the maximum"));
    }
    let mean = bucket.sum / count_as_f64(usize::try_from(bucket.count).unwrap_or(usize::MAX));
    let slack = (bucket.max - bucket.min).abs() * 1e-9 + f64::EPSILON * mean.abs();
    if mean < bucket.min - slack || mean > bucket.max + slack {
        return Err(invalid("the mean is outside the minimum and the maximum"));
    }
    Ok(Cell { index, count: bucket.count, min: bucket.min, max: bucket.max, sum: bucket.sum })
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use sysora_telemetry::{Labels, SeriesKey, Timestamp};

    use super::{BUCKET_BYTES, Bucket, TierConfig, TierError, TierOutcome, TierSpec, TierStore};
    use crate::Point;

    fn config(metrics: &[&str]) -> TierConfig {
        TierConfig {
            specs: vec![
                TierSpec { width_seconds: 60, capacity: 4 },
                TierSpec { width_seconds: 600, capacity: 3 },
            ],
            metrics: metrics.iter().map(|name| (*name).to_owned()).collect::<BTreeSet<_>>(),
            max_series: 2,
        }
    }

    fn key(name: &str) -> SeriesKey {
        SeriesKey::bare(name.to_owned())
    }

    fn point(seconds: u64, value: f64) -> Point {
        Point { at: Timestamp::from_unix_millis(seconds * 1_000), value }
    }

    fn store(metrics: &[&str]) -> TierStore {
        TierStore::new(config(metrics)).unwrap()
    }

    #[test]
    fn points_in_the_same_minute_fold_into_one_bucket_with_min_max_mean_and_count() {
        let mut tiers = store(&["mem.available_bytes"]);
        let key = key("mem.available_bytes");
        for (second, value) in [(0, 10.0), (20, 30.0), (59, 20.0)] {
            assert_eq!(tiers.record(&key, point(second, value)), TierOutcome::Recorded);
        }
        let buckets = tiers.buckets(&key, 0);
        assert_eq!(buckets.len(), 1);
        let bucket = buckets[0];
        assert_eq!(bucket.start, Timestamp::from_unix_millis(0));
        assert_eq!((bucket.min, bucket.max, bucket.count), (10.0, 30.0, 3));
        assert!((bucket.mean() - 20.0).abs() < 1e-12);
    }

    #[test]
    fn a_new_minute_opens_a_new_bucket_and_the_coarse_tier_keeps_folding() {
        let mut tiers = store(&["m"]);
        let key = key("m");
        for minute in 0..5_u64 {
            tiers.record(&key, point(minute * 60, f64::from(u32::try_from(minute).unwrap())));
        }
        assert_eq!(tiers.buckets(&key, 0).len(), 4);
        let coarse = tiers.buckets(&key, 1);
        assert_eq!(coarse.len(), 1);
        assert_eq!((coarse[0].min, coarse[0].max, coarse[0].count), (0.0, 4.0, 5));
        assert_eq!(coarse[0].width_seconds, 600);
    }

    #[test]
    fn the_oldest_bucket_is_dropped_when_a_tier_is_full() {
        let mut tiers = store(&["m"]);
        let key = key("m");
        for minute in 0..10_u64 {
            tiers.record(&key, point(minute * 60, 1.0));
        }
        let starts: Vec<u64> = tiers
            .buckets(&key, 0)
            .iter()
            .map(|bucket| bucket.start.as_unix_millis() / 60_000)
            .collect();
        assert_eq!(starts, [6, 7, 8, 9]);
        assert_eq!(tiers.bucket_count(), 4 + 1);
    }

    #[test]
    fn only_the_selected_metrics_are_kept() {
        let mut tiers = store(&["kept"]);
        assert_eq!(tiers.record(&key("other"), point(0, 1.0)), TierOutcome::NotTracked);
        assert_eq!(tiers.record(&key("kept"), point(0, 1.0)), TierOutcome::Recorded);
        assert_eq!(tiers.series_count(), 1);
        assert!(tiers.tracks("kept"));
        assert!(!tiers.tracks("other"));
    }

    #[test]
    fn a_metric_added_with_track_is_kept_from_then_on_and_only_once() {
        let mut tiers = store(&["kept"]);
        assert_eq!(tiers.record(&key("later"), point(0, 1.0)), TierOutcome::NotTracked);
        assert!(tiers.track("later"));
        assert!(!tiers.track("later"));
        assert!(tiers.tracks("later"));
        assert_eq!(tiers.record(&key("later"), point(60, 2.0)), TierOutcome::Recorded);
        assert_eq!(tiers.buckets(&key("later"), 0).len(), 1);
    }

    #[test]
    fn each_label_set_is_its_own_series_and_the_number_of_series_is_capped_and_counted() {
        let mut tiers = store(&["fs.avail_bytes"]);
        let on = |mount: &str| {
            SeriesKey::new("fs.avail_bytes", Labels::single("mount", mount.to_owned()))
        };
        assert_eq!(tiers.record(&on("/"), point(0, 1.0)), TierOutcome::Recorded);
        assert_eq!(tiers.record(&on("/var"), point(0, 1.0)), TierOutcome::Recorded);
        assert_eq!(tiers.record(&on("/home"), point(0, 1.0)), TierOutcome::SeriesLimit);
        assert_eq!(tiers.record(&on("/home"), point(60, 1.0)), TierOutcome::SeriesLimit);
        assert_eq!(tiers.record(&on("/"), point(60, 2.0)), TierOutcome::Recorded);
        assert_eq!(tiers.series_count(), 2);
        assert_eq!(tiers.totals().rejected_series, 2);
    }

    #[test]
    fn a_point_older_than_the_newest_bucket_is_counted_and_not_merged() {
        let mut tiers = store(&["m"]);
        let key = key("m");
        tiers.record(&key, point(600, 5.0));
        assert_eq!(tiers.record(&key, point(30, 9.0)), TierOutcome::Late);
        assert_eq!(tiers.totals().late_points, 1);
        let buckets = tiers.buckets(&key, 0);
        assert_eq!(buckets.len(), 1);
        assert_eq!(buckets[0].max, 5.0);
    }

    #[test]
    fn a_timestamp_beyond_the_range_of_a_bucket_index_is_refused_and_counted() {
        let mut tiers = store(&["m"]);
        let far = Point { at: Timestamp::from_unix_millis(u64::MAX / 2), value: 1.0 };
        assert_eq!(tiers.record(&key("m"), far), TierOutcome::OutOfRange);
        assert_eq!(tiers.totals().out_of_range, 1);
        assert_eq!(tiers.series_count(), 1);
        assert_eq!(tiers.bucket_count(), 0);
    }

    #[test]
    fn a_window_of_bucket_means_feeds_the_same_trend_arithmetic_as_raw_points() {
        let mut tiers = TierStore::new(TierConfig {
            specs: vec![TierSpec { width_seconds: 60, capacity: 100 }],
            metrics: BTreeSet::from(["m".to_owned()]),
            max_series: 1,
        })
        .unwrap();
        let key = key("m");
        for minute in 0..30_u64 {
            let value = 1_000.0 - 10.0 * f64::from(u32::try_from(minute).unwrap());
            tiers.record(&key, point(minute * 60, value));
            tiers.record(&key, point(minute * 60 + 30, value));
        }
        let window = tiers.window(&key, 0, 20).unwrap();
        assert_eq!(window.len(), 20);
        let trend = window.trend().unwrap();
        assert!((trend.slope_per_second + 10.0 / 60.0).abs() < 1e-9);
        assert!(tiers.window(&key, 5, 20).is_none());
        assert!(tiers.window(&SeriesKey::bare("absent"), 0, 20).is_none());
    }

    #[test]
    fn a_bucket_midpoint_lies_in_the_middle_of_its_width() {
        let bucket = Bucket {
            start: Timestamp::from_unix_millis(120_000),
            width_seconds: 60,
            min: 1.0,
            max: 1.0,
            sum: 1.0,
            count: 1,
        };
        assert_eq!(bucket.midpoint(), Timestamp::from_unix_millis(150_000));
    }

    #[test]
    fn suspending_drops_the_history_and_stops_recording_until_it_resumes() {
        let mut tiers = store(&["m"]);
        tiers.record(&key("m"), point(0, 1.0));
        tiers.suspend();
        assert!(tiers.is_suspended());
        assert_eq!(tiers.series_count(), 0);
        assert_eq!(tiers.record(&key("m"), point(60, 1.0)), TierOutcome::Suspended);
        assert_eq!(tiers.series_count(), 0);
        tiers.resume();
        assert_eq!(tiers.record(&key("m"), point(120, 1.0)), TierOutcome::Recorded);
    }

    #[test]
    fn the_declared_size_is_the_series_cap_times_the_capacity_of_every_tier() {
        let tiers = store(&["m"]);
        assert_eq!(tiers.declared_bytes(), 2 * (4 + 3) * BUCKET_BYTES);
        let defaults = TierConfig::default();
        let bytes = defaults.declared_bytes();
        assert_eq!(bytes, 64 * (1_440 + 1_008) * 32);
        assert!(bytes < 6 * 1024 * 1024);
    }

    #[test]
    fn used_bytes_follow_the_series_that_exist() {
        let mut tiers = store(&["m"]);
        assert_eq!(tiers.used_bytes(), 0);
        tiers.record(&key("m"), point(0, 1.0));
        assert_eq!(tiers.used_bytes(), (4 + 3) * BUCKET_BYTES);
    }

    #[test]
    fn a_bad_configuration_is_refused_with_the_reason() {
        let bad = |change: fn(&mut TierConfig)| {
            let mut config = config(&["m"]);
            change(&mut config);
            TierStore::new(config).unwrap_err()
        };
        assert_eq!(bad(|config| config.specs.clear()), TierError::NoTiers);
        assert_eq!(
            bad(|config| config.specs = vec![TierSpec { width_seconds: 60, capacity: 1 }; 5]),
            TierError::TooManyTiers
        );
        assert_eq!(bad(|config| config.specs[0].capacity = 0), TierError::EmptyTier);
        assert_eq!(bad(|config| config.specs[0].width_seconds = 0), TierError::EmptyTier);
        assert_eq!(bad(|config| config.specs[1].width_seconds = 60), TierError::UnorderedTiers);
        assert_eq!(bad(|config| config.max_series = 0), TierError::NoSeries);
        assert!(matches!(
            bad(|config| config.specs[0].capacity = usize::MAX),
            TierError::TooLarge { .. }
        ));
        assert!(matches!(bad(|config| config.max_series = 1_000_000), TierError::TooLarge { .. }));
    }

    fn filled() -> TierStore {
        let mut tiers = store(&["a", "b"]);
        for minute in 0..6_u64 {
            tiers.record(
                &key("a"),
                point(minute * 60 + 5, f64::from(u32::try_from(minute).unwrap())),
            );
            tiers.record(&key("b"), point(minute * 60 + 7, 100.0));
        }
        tiers
    }

    #[test]
    fn exported_tiers_import_into_an_empty_store_with_identical_buckets() {
        let original = filled();
        let exported = original.export();
        assert_eq!(exported.len(), 2);
        let mut copy = store(&["a", "b"]);
        let report = copy.import(exported).unwrap();
        assert_eq!((report.series, report.skipped), (2, 0));
        assert_eq!(report.buckets, original.bucket_count());
        for name in ["a", "b"] {
            for tier in 0..2 {
                assert_eq!(copy.buckets(&key(name), tier), original.buckets(&key(name), tier));
            }
        }
    }

    #[test]
    fn imported_history_keeps_growing_with_new_points() {
        let original = filled();
        let mut copy = store(&["a", "b"]);
        copy.import(original.export()).unwrap();
        copy.record(&key("a"), point(6 * 60, 42.0));
        let buckets = copy.buckets(&key("a"), 0);
        assert_eq!(buckets.last().map(|bucket| bucket.max), Some(42.0));
        assert_eq!(buckets.len(), 4);
    }

    #[test]
    fn series_that_are_no_longer_selected_or_beyond_the_cap_are_skipped_and_counted() {
        let original = filled();
        let mut narrow = store(&["a"]);
        let report = narrow.import(original.export()).unwrap();
        assert_eq!((report.series, report.skipped), (1, 1));
        let mut tight =
            TierStore::new(TierConfig { max_series: 1, ..config(&["a", "b"]) }).unwrap();
        let report = tight.import(original.export()).unwrap();
        assert_eq!((report.series, report.skipped), (1, 1));
    }

    #[test]
    fn a_series_that_is_already_tracked_is_not_overwritten_by_an_import() {
        let mut live = store(&["a", "b"]);
        live.record(&key("a"), point(0, 7.0));
        let report = live.import(filled().export()).unwrap();
        assert_eq!((report.series, report.skipped), (1, 1));
        assert_eq!(live.buckets(&key("a"), 0)[0].max, 7.0);
        assert_eq!(live.buckets(&key("a"), 0).len(), 1);
        assert_eq!(live.buckets(&key("b"), 0).len(), 4);
    }

    #[test]
    fn an_import_that_holds_one_invalid_bucket_changes_nothing() {
        let mut exported = filled().export();
        exported[1].tiers[0][2].count = 0;
        let mut target = store(&["a", "b"]);
        let error = target.import(exported).unwrap_err();
        assert!(matches!(error, TierError::InvalidBucket { .. }), "{error}");
        assert_eq!(target.series_count(), 0);
    }

    type Mutation = fn(&mut Bucket);

    fn break_the_width(bucket: &mut Bucket) {
        bucket.width_seconds = 30;
    }

    fn misalign(bucket: &mut Bucket) {
        bucket.start = Timestamp::from_unix_millis(61_000);
    }

    fn empty(bucket: &mut Bucket) {
        bucket.count = 0;
    }

    fn poison(bucket: &mut Bucket) {
        bucket.sum = f64::NAN;
    }

    fn invert(bucket: &mut Bucket) {
        bucket.min = bucket.max + 1.0;
    }

    fn shift_the_mean(bucket: &mut Bucket) {
        bucket.sum = bucket.max + 1_000.0 * f64::from(bucket.count);
    }

    fn move_out_of_range(bucket: &mut Bucket) {
        bucket.start = Timestamp::from_unix_millis(u64::MAX - 59_999);
    }

    #[test]
    fn invalid_buckets_are_named_by_what_is_wrong_with_them() {
        let mutations: [(&str, Mutation); 7] = [
            ("the width does not match", break_the_width),
            ("not aligned", misalign),
            ("holds no points", empty),
            ("not finite", poison),
            ("minimum is above", invert),
            ("mean is outside", shift_the_mean),
            ("out of range", move_out_of_range),
        ];
        for (expected, mutate) in mutations {
            let mut exported = filled().export();
            mutate(&mut exported[0].tiers[0][0]);
            let error = store(&["a", "b"]).import(exported).unwrap_err().to_string();
            assert!(error.contains(expected), "{expected}: {error}");
        }
    }

    #[test]
    fn buckets_that_are_not_in_increasing_order_are_refused() {
        let mut exported = filled().export();
        exported[0].tiers[0].swap(0, 1);
        let error = store(&["a", "b"]).import(exported).unwrap_err().to_string();
        assert!(error.contains("increasing order"), "{error}");
    }

    #[test]
    fn a_series_with_the_wrong_number_of_resolutions_is_refused() {
        let mut exported = filled().export();
        exported[0].tiers.pop();
        let error = store(&["a", "b"]).import(exported).unwrap_err();
        assert!(matches!(error, TierError::WrongResolutions { expected: 2, .. }), "{error}");
    }

    #[test]
    fn a_tier_larger_than_its_capacity_keeps_only_the_newest_buckets_on_import() {
        let original = filled();
        let mut small = TierStore::new(TierConfig {
            specs: vec![
                TierSpec { width_seconds: 60, capacity: 2 },
                TierSpec { width_seconds: 600, capacity: 3 },
            ],
            metrics: BTreeSet::from(["a".to_owned()]),
            max_series: 2,
        })
        .unwrap();
        small.import(original.export()).unwrap();
        let starts: Vec<u64> = small
            .buckets(&key("a"), 0)
            .iter()
            .map(|bucket| bucket.start.as_unix_millis() / 60_000)
            .collect();
        assert_eq!(starts, [4, 5]);
    }
}
