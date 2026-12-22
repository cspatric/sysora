use std::time::Duration;

use serde::{Deserialize, Serialize};
use sysora_event_engine::{Bucket, Interruption, Point, Series, SeriesStore};
use sysora_telemetry::{SeriesKey, Timestamp};

use crate::trend::median_step_seconds;

const PARTIAL_BUCKET_SHARE: u64 = 3;

#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HistoryMode {
    #[default]
    Raw,
    Tiered,
}

impl HistoryMode {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Raw => "raw",
            Self::Tiered => "tiered",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Source {
    Raw,
    Tier,
}

#[derive(Clone, Debug, PartialEq)]
pub struct History {
    pub points: Vec<Point>,
    pub source: Source,
    pub resolution_seconds: u32,
    pub cut: Option<Interruption>,
}

impl History {
    pub fn raw(points: Vec<Point>) -> Self {
        Self { points, source: Source::Raw, resolution_seconds: 0, cut: None }
    }
}

pub fn select(
    store: &SeriesStore,
    key: &SeriesKey,
    now: Timestamp,
    lookback: Duration,
    reading: HistoryMode,
) -> Option<History> {
    let series = store.get(key)?;
    if reading == HistoryMode::Tiered
        && series.dropped() > 0
        && lookback > raw_retention(store, series)
        && let Some(history) = tiered(store, key, series, now, lookback)
    {
        return Some(history);
    }
    Some(raw(series, now, lookback))
}

fn raw_retention(store: &SeriesStore, series: &Series) -> Duration {
    let capacity = u32::try_from(store.limits().capacity_per_series.get()).unwrap_or(u32::MAX);
    let step = match series.period() {
        period if !period.is_zero() => period,
        _ => {
            let newest: Vec<Point> = series.points().rev().take(16).collect();
            let seconds: Vec<Point> = newest.into_iter().rev().collect();
            Duration::from_secs_f64(median_step_seconds(&seconds).unwrap_or(0.0))
        }
    };
    step.saturating_mul(capacity)
}

fn raw(series: &Series, now: Timestamp, lookback: Duration) -> History {
    let since = now.saturating_sub(lookback);
    let within = series.points().rev().take_while(|point| point.at >= since).count();
    let usable = within.min(series.segment_len());
    let mut points: Vec<Point> = series.points().rev().take(usable).collect();
    points.reverse();
    let cut = series.last_interruption().filter(|_| within > usable);
    History { points, source: Source::Raw, resolution_seconds: 0, cut }
}

fn tiered(
    store: &SeriesStore,
    key: &SeriesKey,
    series: &Series,
    now: Timestamp,
    lookback: Duration,
) -> Option<History> {
    let tiers = store.tiers()?;
    if tiers.is_suspended() || !tiers.tracks(key.name()) {
        return None;
    }
    let specs = tiers.specs();
    let tier = specs
        .iter()
        .position(|spec| {
            Duration::from_secs(u64::from(spec.width_seconds))
                .saturating_mul(u32::try_from(spec.capacity).unwrap_or(u32::MAX))
                >= lookback
        })
        .unwrap_or(specs.len().checked_sub(1)?);
    let width = specs[tier].width_seconds;
    let since = now.saturating_sub(lookback);
    let mut buckets: Vec<Bucket> = tiers
        .buckets(key, tier)
        .into_iter()
        .filter(|bucket| bucket.start >= since && bucket.start <= now)
        .collect();
    let cut = series
        .last_interruption()
        .filter(|interruption| buckets.iter().any(|bucket| bucket.start < interruption.at));
    if let Some(interruption) = cut {
        buckets.retain(|bucket| bucket.start >= interruption.at);
    }
    let points: Vec<Point> = buckets.iter().filter_map(|bucket| point_of(bucket, now)).collect();
    (!points.is_empty()).then_some(History {
        points,
        source: Source::Tier,
        resolution_seconds: width,
        cut,
    })
}

fn point_of(bucket: &Bucket, now: Timestamp) -> Option<Point> {
    let start = bucket.start.as_unix_millis();
    let end = start + u64::from(bucket.width_seconds) * 1_000;
    if end <= now.as_unix_millis() {
        return Some(Point { at: bucket.midpoint(), value: bucket.mean() });
    }
    let elapsed = now.as_unix_millis().saturating_sub(start);
    let enough = elapsed * PARTIAL_BUCKET_SHARE >= u64::from(bucket.width_seconds) * 1_000;
    enough.then(|| Point {
        at: Timestamp::from_unix_millis(start + elapsed / 2),
        value: bucket.mean(),
    })
}

#[cfg(test)]
mod tests {
    use std::num::NonZeroUsize;
    use std::time::Duration;

    use sysora_event_engine::{SeriesStore, StoreLimits, TierConfig, TierSpec};
    use sysora_telemetry::{GapReason, Metric, Sample, SeriesKey, Timestamp, Unit};

    use super::{HistoryMode, Source, select};

    const METRIC: Metric = Metric::gauge("fs.avail_bytes", Unit::Bytes);
    const BASE: u64 = 1_700_000_040;

    fn at(seconds: u64) -> Timestamp {
        Timestamp::from_unix_millis((BASE + seconds) * 1_000)
    }

    fn key() -> SeriesKey {
        SeriesKey::bare("fs.avail_bytes".to_owned())
    }

    fn store(capacity: usize, tiers: bool) -> SeriesStore {
        let limits = StoreLimits {
            capacity_per_series: NonZeroUsize::new(capacity).unwrap(),
            max_series: 8,
        };
        let store = SeriesStore::new(limits);
        if !tiers {
            return store;
        }
        let config = TierConfig {
            specs: vec![
                TierSpec { width_seconds: 60, capacity: 120 },
                TierSpec { width_seconds: 600, capacity: 100 },
            ],
            metrics: ["fs.avail_bytes".to_owned()].into_iter().collect(),
            max_series: 4,
        };
        store.with_tiers(config).unwrap()
    }

    fn feed(store: &mut SeriesStore, from: u64, to: u64, step: u64) {
        let mut second = from;
        while second < to {
            let value = 1_000_000.0 - 10.0 * f64::from(u32::try_from(second).unwrap());
            store.ingest(&[Sample::new(&METRIC, value, at(second))]);
            second += step;
        }
    }

    #[test]
    fn a_missing_series_has_no_history() {
        let store = store(100, true);
        assert_eq!(select(&store, &key(), at(0), Duration::from_secs(60), HistoryMode::Raw), None);
    }

    #[test]
    fn the_raw_reading_returns_the_newest_points_inside_the_lookback() {
        let mut store = store(1_000, true);
        feed(&mut store, 0, 600, 10);
        let history =
            select(&store, &key(), at(590), Duration::from_secs(100), HistoryMode::Raw).unwrap();
        assert_eq!(history.source, Source::Raw);
        assert_eq!(history.resolution_seconds, 0);
        assert_eq!(history.points.len(), 11);
        assert_eq!(history.points.last().unwrap().at, at(590));
        assert_eq!(history.cut, None);
    }

    #[test]
    fn a_raw_window_stops_at_the_last_interruption_and_names_it() {
        let mut store = store(1_000, true);
        feed(&mut store, 0, 300, 10);
        store.interrupt(&key(), at(300), GapReason::CounterReset);
        feed(&mut store, 300, 400, 10);
        let history =
            select(&store, &key(), at(390), Duration::from_secs(600), HistoryMode::Raw).unwrap();
        assert_eq!(history.points.len(), 10);
        assert_eq!(history.cut.unwrap().reason, GapReason::CounterReset);
        let inside =
            select(&store, &key(), at(390), Duration::from_secs(50), HistoryMode::Raw).unwrap();
        assert_eq!(inside.cut, None);
    }

    #[test]
    fn a_lookback_the_raw_ring_covers_never_goes_to_a_tier() {
        let mut store = store(1_000, true);
        feed(&mut store, 0, 3_000, 10);
        let history =
            select(&store, &key(), at(2_990), Duration::from_secs(900), HistoryMode::Tiered)
                .unwrap();
        assert_eq!(history.source, Source::Raw);
    }

    #[test]
    fn a_raw_ring_that_never_wrapped_holds_the_whole_history_even_for_a_longer_lookback() {
        let mut store = store(1_000, true);
        feed(&mut store, 0, 6_000, 10);
        assert_eq!(store.get(&key()).unwrap().dropped(), 0);
        let history =
            select(&store, &key(), at(5_990), Duration::from_secs(90_000), HistoryMode::Tiered)
                .unwrap();
        assert_eq!(history.source, Source::Raw);
        assert_eq!(history.points.len(), 600);
        assert_eq!(history.resolution_seconds, 0);
    }

    #[test]
    fn the_first_point_the_raw_ring_drops_moves_a_long_lookback_to_a_tier() {
        let mut store = store(600, true);
        feed(&mut store, 0, 6_000, 10);
        assert_eq!(store.get(&key()).unwrap().dropped(), 0);
        let whole =
            select(&store, &key(), at(5_990), Duration::from_secs(9_000), HistoryMode::Tiered)
                .unwrap();
        assert_eq!(whole.source, Source::Raw);
        feed(&mut store, 6_000, 6_010, 10);
        assert_eq!(store.get(&key()).unwrap().dropped(), 1);
        let after =
            select(&store, &key(), at(6_000), Duration::from_secs(9_000), HistoryMode::Tiered)
                .unwrap();
        assert_eq!(after.source, Source::Tier);
    }

    #[test]
    fn a_lookback_longer_than_the_raw_ring_reads_the_finest_tier_that_covers_it() {
        let mut store = store(60, true);
        feed(&mut store, 0, 7_200, 10);
        let short =
            select(&store, &key(), at(7_190), Duration::from_secs(3_600), HistoryMode::Tiered)
                .unwrap();
        assert_eq!(short.source, Source::Tier);
        assert_eq!(short.resolution_seconds, 60);
        let long =
            select(&store, &key(), at(7_190), Duration::from_secs(20_000), HistoryMode::Tiered)
                .unwrap();
        assert_eq!(long.source, Source::Tier);
        assert_eq!(long.resolution_seconds, 600);
        assert!(long.points.windows(2).all(|pair| pair[0].at < pair[1].at));
    }

    #[test]
    fn a_tier_point_is_the_mean_of_its_bucket_at_the_middle_of_the_bucket() {
        let mut store = store(10, true);
        feed(&mut store, 0, 600, 10);
        let history =
            select(&store, &key(), at(599), Duration::from_secs(3_600), HistoryMode::Tiered)
                .unwrap();
        assert_eq!(history.source, Source::Tier);
        let first = history.points.first().unwrap();
        assert_eq!(first.at.as_unix_millis() % 60_000, 30_000);
    }

    #[test]
    fn the_bucket_in_progress_is_used_only_once_a_third_of_it_has_elapsed() {
        let mut store = store(10, true);
        feed(&mut store, 0, 125, 5);
        let now = at(124);
        let history =
            select(&store, &key(), now, Duration::from_secs(3_600), HistoryMode::Tiered).unwrap();
        let last = history.points.last().unwrap();
        assert!(last.at <= now, "{last:?}");
        let earlier = at(61);
        let with_little =
            select(&store, &key(), earlier, Duration::from_secs(3_600), HistoryMode::Tiered)
                .unwrap();
        let newest = with_little.points.last().unwrap();
        assert!(newest.at < at(60), "{newest:?}");
    }

    #[test]
    fn a_tier_window_stops_at_the_interruption_and_drops_the_bucket_it_fell_in() {
        let mut store = store(60, true);
        feed(&mut store, 0, 1_830, 10);
        store.interrupt(&key(), at(1_830), GapReason::ClockStep);
        feed(&mut store, 1_830, 2_400, 10);
        let history =
            select(&store, &key(), at(2_399), Duration::from_secs(7_200), HistoryMode::Tiered)
                .unwrap();
        assert_eq!(history.cut.unwrap().reason, GapReason::ClockStep);
        assert!(history.points.iter().all(|point| point.at >= at(1_830)));
    }

    #[test]
    fn a_metric_without_tiers_falls_back_to_the_raw_points() {
        let mut store = store(60, false);
        feed(&mut store, 0, 600, 10);
        let history =
            select(&store, &key(), at(590), Duration::from_secs(3_600), HistoryMode::Tiered)
                .unwrap();
        assert_eq!(history.source, Source::Raw);
        assert_eq!(history.points.len(), 60);
    }

    #[test]
    fn suspended_tiers_fall_back_to_the_raw_points() {
        let mut store = store(30, true);
        feed(&mut store, 0, 600, 10);
        store.tiers_mut().unwrap().suspend();
        let history =
            select(&store, &key(), at(590), Duration::from_secs(3_600), HistoryMode::Tiered)
                .unwrap();
        assert_eq!(history.source, Source::Raw);
    }
}
